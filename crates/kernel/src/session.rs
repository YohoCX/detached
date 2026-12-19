//! Agent sessions on their provider's backend, headless: start or resume, prompt, stream, cancel
//! and end, with each turn's snapshots and trust checks and the host's answers to permissions. A
//! view draws `items`.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::mem::take;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use detached_core::adapters::{self, Provider};
use detached_core::api;
use detached_core::backend::{
    self, Account, Backend, Cause, Chip, Config, ContextPart, Event, Events, Exit, Failure, Limit,
    Mode, Model, Part, Piece, Prompt, Question, Setting, SlashCommand, Spec, StopReason, Tool,
    Turn, TurnConfig, Update,
};
use detached_core::chat_index;
use detached_core::chat_settings::Preset;
use detached_core::council::record as council_record;
use detached_core::docs::{Docs, Need};
use detached_core::error::{Error, Result};
use detached_core::git::snapshot::Restore;
use detached_core::host::{self as tools, Act, Call};
use detached_core::knowledge;
use detached_core::limits as quota;
use detached_core::plugins::PluginFilter;
use detached_core::processes::gate;
use detached_core::run_record::{self, LimitShare, Metrics, TurnKind, TurnOutcome, TurnRecord};
use detached_core::sessions;
use detached_core::skills::Skills;
use detached_core::state::{AppState, Cancel};
use detached_core::trust;
use detached_core::types::{FileChange, RepoInfo, Side};
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use futures::future::{Either, select};
use gpui::{App, AppContext, Context, Entity, Global, Task, WeakEntity};
use serde::{Deserialize, Serialize};

use crate::activity::{Activity, Notice, ToastSignal};
use crate::blocking::{self, FRAME};
use crate::calls::ScopeId;
use crate::host::Identity;
use crate::inbox::{self, Wake};
use crate::resource::{self, Policy, Resource};
use crate::settings::Settings;
use crate::waiting;
use crate::workspace::Workspace;

pub mod limits;
mod mission;
pub mod plan_loop;
mod prompt_rows;
use prompt_rows::PromptRows;
pub mod resources;
mod transcript;
pub mod work;
pub(crate) use transcript::{ChatDeltas, Transcripts};
use transcript::{ItemChange, Transcript};

/// The mode that `set` takes back after a model without it.
pub const AUTO: &str = Mode::Auto.as_str();

pub const OUT_OF_EXTRA_USAGE: &str = "Claude Agent is out of extra usage: past the plan's limits \
    this session drew from extra usage, and that has run out. Claude in a terminal tab (`claude`) \
    stays on the plan's limits.";

pub const HISTORY_UNAVAILABLE: &str = "History unavailable: the session goes on without it.";

const TRUST_CHANGED: &str = "The repo's agent settings changed, so the session ended. A new one \
    loads them only once you trust them.";

const WAKE_MODE_TIMEOUT: Duration = Duration::from_secs(10);
const TRUST_WAKE: &str = "New messages wait: this chat stopped because its settings changed. Your next message reopens it.";
const WAKE_RETRY: Duration = Duration::from_secs(30);
const WAKE_RETRIES: u8 = 3;

/// Restarts after crashes within `RESTART_WINDOW`; past them the session stays ended.
const RESTARTS: usize = 3;
const RESTART_WINDOW: Duration = Duration::from_secs(10 * 60);
/// The waits before the retries of a turn that failed on a passing API error.
const RETRY_AFTER: [Duration; 3] = [
    Duration::from_secs(30),
    Duration::from_secs(120),
    Duration::from_secs(600),
];

/// The prompt of a turn the host starts by itself after a crash or a limit's reset.
pub const CONTINUE: &str = "Continue where you left off.";

const CONTINUE_ASSEMBLY: &str = "The approved session assembly succeeded. Continue the task using \
the session's current checkouts. Check what already completed before taking further actions. \
Do not repeat the assembly or actions already performed.";

pub const NO_DONE: &str = "The turn ended without `done`.";

const RESTORE_STALE: &str =
    "The files changed since that list, so nothing was restored. Check the new one.";

pub const TRUST_STALE: &str = "The repo's agent settings changed mid-turn. The agent keeps the ones \
    it started with, and the session ends with this turn.";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum State {
    Starting,
    Idle,
    /// A turn runs, its end sequence included.
    Running,
    Ended(End),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum End {
    /// By the host.
    Closed,
    Hibernated,
    /// Its agent exited: what it said.
    Crashed(String),
    /// A trust item of its tree changed.
    Trust,
    /// It could not start.
    Failed(String),
}

/// A permission request's answer.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Answer {
    Waiting,
    Once,
    /// By the user, or by a rule the user set.
    Always,
    Rejected,
    /// The turn ended or was cancelled first.
    Gone,
    /// By the chat's Auto or Full mode, without asking.
    Auto,
}

/// Where going back to before a turn stands.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Back {
    Idle,
    Working,
    /// For the user to confirm.
    Planned {
        id: String,
        plan: Restore,
    },
    /// Restored; going back from `undo` to `after` undoes it.
    Done {
        undo: String,
        after: String,
    },
    Failed(String),
}

#[derive(Clone, Serialize, Deserialize)]
pub enum RestoreAction {
    Plan,
    Confirm(String),
    Cancel(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Item {
    User(String),
    /// What the user message before it carried.
    Attached(Vec<Chip>),
    Text(String),
    Thought(String),
    Tool(Tool),
    Ask {
        id: String,
        tool: Tool,
        answer: Answer,
        /// What an "Always" answer would allow, for the card; None when Always takes no rule.
        always: Option<String>,
        /// Questions for the user, answered by `answer_questions`.
        questions: Vec<Question>,
    },
    /// What a turn changed in one repo's worktree, between two snapshots.
    Changes {
        id: String,
        repo: String,
        start: String,
        end: String,
        files: Vec<FileChange>,
        back: Back,
    },
    /// Docs that cover files the turn changed in `repo`: "docs may need".
    Docs {
        repo: String,
        needs: Vec<Need>,
    },
    /// A turn ended: how and after how long.
    End {
        stop: Option<StopReason>,
        ms: u64,
        config: TurnConfig,
        record: Option<Arc<TurnRecord>>,
    },
    PastTurn(TurnConfig),
    Note(String),
    /// An operation that failed: a start, a prompt, a turn, a snapshot, a setting.
    Error(String),
    /// Reported through the host's tools.
    Act(Act),
    /// A turn the host started on new messages, with `inbox::WAKE` as its prompt.
    Woken,
}

/// A council participant's place: whom its tools answer as, and the repo whose acceptance of its
/// tree's trust files counts; None never loads them. It takes no snapshots.
#[derive(Clone, Debug)]
pub struct Seat {
    pub who: Identity,
    pub accept: Option<String>,
}

struct ActiveTurn {
    began: Instant,
    began_ms: i64,
    starts: Vec<(String, String)>,
    metrics: Metrics,
    model_choice: Option<String>,
    reported: Option<(Instant, i64)>,
    cost: Option<f64>,
    scope: Option<run_record::Scope>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendMode {
    Send,
    Steer,
    Queue,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum PromptState {
    Queued,
    Sent,
    Returned,
    Unconfirmed,
}

pub struct Submission {
    pub prompt: Prompt,
    pub(crate) receipt: Option<String>,
    pub queue_key: u64,
}

impl Submission {
    pub(crate) fn new(prompt: Prompt, receipt: Option<String>) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            prompt,
            receipt,
            queue_key: NEXT.fetch_add(1, Ordering::Relaxed),
        }
    }
}

impl From<Prompt> for Submission {
    fn from(prompt: Prompt) -> Self {
        Self::new(prompt, None)
    }
}

struct Steering {
    submission: Submission,
    at: usize,
    return_on_rejection: bool,
    returned: VecDeque<Submission>,
}

struct PreparedTurn {
    trees: Vec<(Result<String>, String)>,
}

pub struct Session {
    entry_id: String,
    runtime_generation: Option<String>,
    mirrored_revision: u64,
    mirrored_queue: Vec<(String, Vec<Chip>)>,
    mirrored_worker: bool,
    mirrored_turn_began_ms: Option<i64>,
    mirrored_metrics: Option<Metrics>,
    mirrored_resources: Option<resources::Usage>,
    mirrored_limits_support: bool,
    mirrored_recovering: bool,
    workspace: ScopeId,
    pub spec: Spec,
    /// Whom its host tools answer as.
    pub who: Identity,
    pub seat: Option<Seat>,
    worker: Option<Worker>,
    worker_scope: Option<run_record::Scope>,
    plugin_filter: Arc<RwLock<PluginFilter>>,
    plugin_cancel: Arc<Mutex<Cancel>>,
    step_tree: Option<String>,
    /// Input and output tokens of its turns.
    pub tokens: u64,
    /// How the last turn failed, if it did.
    pub failure: Option<Failure>,
    pub state: State,
    pub items: Vec<Item>,
    structure_rev: u64,
    last_item_rev: u64,
    /// The agent's id, which a resume takes.
    pub id: Option<String>,
    pub config: Vec<Config>,
    /// Context fill: used and size. None until reported, never a guessed zero.
    pub usage: Option<(u64, u64)>,
    pub cost: Option<f64>,
    /// The agent's version, from `Opened`.
    pub version: Option<String>,
    pub models: Vec<Model>,
    pub commands: Option<Vec<SlashCommand>>,
    pub account: Option<Account>,
    /// The tasks running now.
    pub tasks: Vec<backend::Task>,
    /// The context's parts, as last reported.
    pub parts: Vec<ContextPart>,
    /// Whether the agent takes images in a prompt.
    pub images: bool,
    /// The latest limits response from this connection, for the session CLI.
    pub limits: Option<Vec<Limit>>,
    /// What this session's agent turned out to lack.
    pub lacks: Vec<Piece>,
    /// Items before this came before the session started: on a resume, its history.
    pub history: usize,
    /// Prompts given while the session starts or a turn runs, one turn each once it has ended well.
    pub queue: VecDeque<Submission>,
    steering: Option<Steering>,
    prompt_states: BTreeMap<String, PromptState>,
    /// The last transcript item of each remote prompt carries its delivery status.
    prompt_rows: PromptRows,
    /// The attachments of `unsent` or `returned`, which come back with their text.
    pub kept: Vec<Part>,
    /// A prompt to send in the next session, with `queue` behind it.
    pub unsent: Option<String>,
    /// A prompt to put back in the composer.
    pub returned: Option<String>,
    /// The agent refused a switch since this was last taken: what it kept is in `config`.
    pub refused: bool,
    /// Settings picked while the session starts or woken turns run, applied once it has or they
    /// ended.
    picked: Vec<Setting>,
    /// Waiting asks by id, with their keys; dropped before `open`, so their answers go out first.
    replies: HashMap<String, (backend::Reply, Option<String>)>,
    assembly: Option<AssemblyChange>,
    assembly_resume: Option<Access>,
    gate_op: Option<blocking::QueryId>,
    /// Dropped, it closes on its backend.
    open: Option<Box<dyn backend::Session>>,
    access: Access,
    /// The trust paths its backend keeps from loading mid-turn.
    blocks: &'static [&'static str],
    backend: &'static dyn Backend,
    /// "Always allow" answers, kept by the host: the asks' keys.
    rules: Vec<String>,
    turn: Option<ActiveTurn>,
    last_run: Option<Arc<TurnRecord>>,
    /// Set while a running turn is cancelled to end the session.
    ending: Option<End>,
    /// True while `finish_session` is removing this session's worktrees.
    finishing: bool,
    /// The running turn was cancelled; a cancel asked before its prompt went out follows it.
    cancelled: bool,
    /// Items before this are whole: the last `Break` came after them.
    whole: usize,
    tools: HashMap<String, usize>,
    /// The running turn reported `done`.
    done: bool,
    /// Woken turns run, one after another: the owner's mode comes back after the last.
    woken: bool,
    wake_pending: bool,
    /// New messages came while it was busy: it is woken once idle.
    pub(crate) wake_due: Option<Wake>,
    /// Restarts after a crash, carried to the session that goes on.
    restarts: Vec<Instant>,
    /// When the crashed agent restarts in a new session.
    restart_at: Option<Instant>,
    /// A crash cut its turn: the session that goes on continues it.
    resume: bool,
    /// When the limit that failed its turn resets, in ms since the epoch: the turn goes on then.
    resume_at: Option<u64>,
    /// When a turn that failed on a passing API error is tried again, and how many tries in a row.
    retry_at: Option<Instant>,
    retries: usize,
    /// The woken turn running counted against its group's cap.
    wake_counted: bool,
    /// Asks for a trust recheck, from the watcher or the agent's own report.
    changed: mpsc::UnboundedSender<()>,
    /// Taken by the recheck loop once the session started.
    changes: Option<mpsc::UnboundedReceiver<()>>,
    _watch: Vec<trust::Watch>,
    _held: Option<gpui::Subscription>,
    _tasks: Vec<Task<()>>,
    hidden: bool,
    hibernation: Option<Task<()>>,
    wake_retry: Option<Task<()>>,
    wake_retries: u8,
}

/// Work for the UI thread: backends' events, and starts' results after the events sent before them.
type Job = Box<dyn FnOnce(&mut App) + Send>;

struct Sessions {
    tx: mpsc::UnboundedSender<Job>,
    /// Ids open on a backend, from `Opened` to `Closed` or `Exited`: two never hold one session.
    open: HashSet<String>,
    /// Ids whose resume has not returned: one ended meanwhile closes only then.
    loading: HashSet<String>,
    /// Resumes of an id still loading or open, which start once that is over.
    waiting: Vec<WeakEntity<Session>>,
    terminal: HashMap<String, Option<oneshot::Sender<()>>>,
    all: Vec<WeakEntity<Session>>,
    loops: HashMap<String, plan_loop::Control>,
    recovering_plans: bool,
}

impl Global for Sessions {}

pub(crate) fn init(cx: &mut App) {
    resources::init(cx);
    let (tx, mut rx) = mpsc::unbounded::<Job>();
    cx.set_global(Sessions {
        tx,
        open: HashSet::new(),
        loading: HashSet::new(),
        waiting: vec![],
        terminal: HashMap::new(),
        all: vec![],
        loops: HashMap::new(),
        recovering_plans: false,
    });
    crate::spawn(cx, async move |cx| {
        while let Some(first) = rx.next().await {
            let mut batch = vec![first];
            batch.extend(std::iter::from_fn(|| rx.try_recv().ok()));
            cx.update(|cx| batch.into_iter().for_each(|job| job(cx)));
            cx.background_executor().timer(FRAME).await;
        }
    })
    .detach();
}

#[derive(Default)]
pub(crate) struct HistoryRevision(pub(crate) u64);

impl Global for HistoryRevision {}

pub(crate) fn history_changed(cx: &mut App) {
    cx.default_global::<HistoryRevision>().0 += 1;
    resource::input(cx, resource::Input::On(resource::On::ChatHistory));
}

/// The sessions alive.
pub fn all(cx: &App) -> impl Iterator<Item = Entity<Session>> {
    cx.global::<Sessions>()
        .all
        .iter()
        .filter_map(WeakEntity::upgrade)
}

struct SessionPlugins {
    core: Arc<AppState>,
    workspace: Option<String>,
    filter: Arc<RwLock<PluginFilter>>,
    cancel: Arc<Mutex<Cancel>>,
    me: WeakEntity<Session>,
    tx: mpsc::UnboundedSender<Job>,
}

impl SessionPlugins {
    fn list_with(&self, spawn: bool) -> Vec<tools::PluginTool> {
        let Ok(all) = detached_core::plugins::list(&self.core, self.workspace.as_deref()) else {
            return vec![];
        };
        let filter = self.filter.read().unwrap().clone();
        let active: Vec<_> = all
            .into_iter()
            .filter(|p| {
                !p.shadowed
                    && p.state == detached_core::plugins::State::On
                    && p.manifest.mcp.is_some()
                    && filter.allows(&p.manifest.id)
            })
            .collect();
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for p in &active {
            *counts.entry(p.mcp_prefix()).or_default() += 1;
        }
        let cancel = self.cancel.lock().unwrap().clone();
        let mut out = Vec::new();
        for p in &active {
            if counts.get(p.mcp_prefix()).copied().unwrap_or_default() > 1 {
                continue;
            }
            let Some(mcp) = &p.manifest.mcp else {
                continue;
            };
            let listed = if spawn {
                detached_core::plugins::mcp::list_tools(&self.core, p, &cancel).ok()
            } else {
                detached_core::plugins::mcp::cached_tools(&self.core, p)
            };
            if let Some(listed) = listed {
                for tool in listed {
                    out.push(tools::PluginTool {
                        plugin: p.manifest.id.clone(),
                        prefix: p.mcp_prefix().to_owned(),
                        exposure: mcp.exposure,
                        tool,
                    });
                }
            }
        }
        out
    }
}

impl tools::PluginHost for SessionPlugins {
    fn list(&self) -> Vec<tools::PluginTool> {
        self.list_with(true)
    }

    fn list_cached(&self) -> Vec<tools::PluginTool> {
        self.list_with(false)
    }

    fn call(
        &self,
        prefix: &str,
        tool: &str,
        arguments: serde_json::Value,
    ) -> std::result::Result<serde_json::Value, String> {
        let all = detached_core::plugins::list(&self.core, self.workspace.as_deref())
            .map_err(|e| e.to_string())?;
        let filter = self.filter.read().unwrap().clone();
        let (mut on, rest): (Vec<_>, Vec<_>) = all
            .into_iter()
            .filter(|p| !p.shadowed && p.manifest.mcp.is_some() && p.mcp_prefix() == prefix)
            .partition(|p| {
                p.state == detached_core::plugins::State::On && filter.allows(&p.manifest.id)
            });
        let plugin = if on.len() > 1 {
            return Err(format!("Multiple plugins use MCP prefix {prefix}"));
        } else if let Some(p) = on.pop() {
            p
        } else if let Some(p) = rest
            .iter()
            .find(|p| p.state == detached_core::plugins::State::On)
        {
            return Err(format!(
                "Plugin {} is off for this session",
                p.manifest.name
            ));
        } else if let Some(p) = rest.into_iter().next() {
            p
        } else {
            return Err(format!("Plugin {prefix} is missing"));
        };
        plugin.require_on().map_err(|e| e.to_string())?;
        let cancel = self.cancel.lock().unwrap().clone();
        if cancel.load(Ordering::SeqCst) {
            return Err(Error::Cancelled.to_string());
        }
        let info = detached_core::plugins::mcp::tool_info(&self.core, &plugin, tool, &cancel)
            .map_err(|e| e.to_string())?;
        if info.always_confirm || !info.read_only {
            self.confirm(&plugin, tool, &arguments, info.always_confirm, &cancel)?;
        }
        detached_core::plugins::mcp::call_tool(&self.core, &plugin, tool, arguments, &cancel)
            .map_err(|e| e.to_string())
    }
}

impl SessionPlugins {
    fn confirm(
        &self,
        plugin: &detached_core::plugins::Plugin,
        tool: &str,
        arguments: &serde_json::Value,
        always_confirm: bool,
        cancel: &Cancel,
    ) -> std::result::Result<(), String> {
        if cancel.load(Ordering::SeqCst) {
            return Err(Error::Cancelled.to_string());
        }
        let plugin_name = if plugin.manifest.name.is_empty() {
            plugin.manifest.id.clone()
        } else {
            plugin.manifest.name.clone()
        };
        let card = backend::Tool {
            id: backend::random(),
            kind: Some("Plugin".into()),
            title: Some(format!("{plugin_name}: {tool}")),
            input: Some(arguments.clone()),
            ..Default::default()
        };
        let (said, answer) = std::sync::mpsc::channel();
        let me = self.me.clone();
        let job: Job = Box::new(move |cx| {
            let Some(session) = me.upgrade() else {
                _ = said.send(Err("The session is gone.".into()));
                return;
            };
            let reply = backend::Reply::new(move |a| _ = said.send(Ok(a)));
            session.update(cx, |s, cx| {
                if s.cancelled || matches!(s.state, State::Ended(_)) {
                    return;
                }
                if always_confirm {
                    s.ask_user(card, None, reply, cx);
                } else {
                    s.ask_action(card, None, reply, cx);
                }
            });
        });
        let gone = || "Detached closed before it answered".to_string();
        self.tx.unbounded_send(job).map_err(|_| gone())?;
        loop {
            match answer.recv_timeout(Duration::from_millis(50)) {
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                    if cancel.load(Ordering::SeqCst) =>
                {
                    return Err(Error::Cancelled.to_string());
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) if backend::call_ended() => {
                    return Err("The agent exited before the call finished".into());
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => return Err("The confirmation request ended.".into()),
                Ok(Ok(backend::Answer::Allow)) => return Ok(()),
                Ok(Ok(backend::Answer::Reject)) => return Err("Declined by the user.".into()),
                Ok(Ok(_)) => return Err("The confirmation request ended.".into()),
                Ok(Err(e)) => return Err(e),
            }
        }
    }
}

/// The host's tools as `who`: each call is answered on the main thread.
fn host_tools(
    who: Identity,
    me: WeakEntity<Session>,
    tx: mpsc::UnboundedSender<Job>,
    core: Option<Arc<AppState>>,
    plugin_host: Option<Arc<dyn tools::PluginHost>>,
) -> backend::Tools {
    let step = who.can.contains(&"report_step");
    let role = if step {
        tools::Role::Step
    } else if who.subject.is_some() || who.council.is_some() {
        tools::Role::Participant
    } else if !who.can.contains(&"forge") {
        tools::Role::Worker
    } else if who.can.contains(&"mission") {
        tools::Role::Mission
    } else if who.can.contains(&"work") {
        tools::Role::Session
    } else {
        tools::Role::Chat
    };
    let answer = move |call| {
        let (said, answer) = std::sync::mpsc::channel();
        let (mut who, me) = (who.clone(), me.clone());
        let repos = match (&core, &who.workset) {
            (Some(core), Some((ws, id))) => {
                Some(sessions::chat_repos(core, ws, id).map_err(|e| e.to_string())?)
            }
            _ => None,
        };
        if let Some(repos) = &repos {
            who.repos = Some(repos.clone());
        }
        let caller = me.clone();
        let job: Job = match call {
            Call::Read(q) => Box::new(move |cx| {
                let session = me.upgrade();
                let read = match session {
                    Some(session) => {
                        let s = session.read(cx);
                        let scope = s.workspace.clone();
                        let who = Identity {
                            session: s.id.clone(),
                            repo: match s.repos(cx).as_slice() {
                                [sole] => Some(sole.clone()),
                                _ => None,
                            },
                            ..who
                        };
                        crate::host::query_in(cx, scope, &who, &q)
                    }
                    None => crate::host::query(cx, &who, &q),
                };
                cx.spawn(async move |_| _ = said.send(read.await.map_err(|e| e.to_string())))
                    .detach();
            }),
            Call::Act(Act::Proc(mut p)) => {
                who.may(&Act::Proc(p.clone()))?;
                Box::new(move |cx| {
                    let Some(session) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let (scope, defaults, active) = {
                        let s = session.read(cx);
                        (s.workspace.clone(), s.repos(cx), s.step_active())
                    };
                    if step && !active {
                        _ = said.send(Err("The plan step is no longer running.".into()));
                        return;
                    }
                    let done = crate::proc::act_in(cx, &scope, &who, Some(&defaults), &mut p);
                    crate::spawn(cx, async move |cx| {
                        let done = done.await;
                        if done.is_ok() {
                            me.update(cx, |s, cx| s.acted(Act::Proc(p), cx)).ok();
                        }
                        _ = said.send(
                            done.map(serde_json::Value::String)
                                .map_err(|e| e.to_string()),
                        );
                    })
                    .detach();
                })
            }
            Call::Act(Act::Define(d)) => {
                who.may(&Act::Define(d.clone()))?;
                Box::new(move |cx| {
                    let Some(me) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = crate::proc::define(cx, &who, me, d);
                    cx.spawn(async move |_| _ = said.send(done.await.map(Into::into)))
                        .detach();
                })
            }
            Call::Act(Act::Forge(act)) => {
                who.may(&Act::Forge(act.clone()))?;
                Box::new(move |cx| {
                    let Some(me) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = crate::forge::act(cx, &who, me, *act);
                    cx.spawn(async move |_| _ = said.send(done.await)).detach();
                })
            }
            Call::Act(Act::Gate(mut check)) => {
                who.may(&Act::Gate(check.clone()))?;
                Box::new(move |cx| {
                    let Some(session) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let (scope, defaults, ready) = {
                        let s = session.read(cx);
                        (
                            s.workspace.clone(),
                            s.repos(cx),
                            s.state == State::Running && !s.cancelled && s.gate_op.is_none(),
                        )
                    };
                    if who.subject.is_some() {
                        _ = said.send(Err("This session cannot gate.".into()));
                        return;
                    }
                    let repo = match who.resolve_repo(
                        &scope,
                        Some(&defaults),
                        check.repo.as_deref(),
                        cx,
                    ) {
                        Ok(r) if r.read_only => {
                            _ = said.send(Err(format!(
                                "{} is a read-only knowledge base repository.",
                                r.name
                            )));
                            return;
                        }
                        Ok(r) => r.path,
                        Err(e) => {
                            _ = said.send(Err(e));
                            return;
                        }
                    };
                    if !ready {
                        _ = said.send(Err("The session cannot start a check right now.".into()));
                        return;
                    }
                    check.repo = Some(repo.clone());
                    let op = blocking::QueryId::new(cx);
                    let id = op.id;
                    session.update(cx, |s, _| s.gate_op = Some(op));
                    let (core, run_repo) = (crate::core(cx).clone(), repo.clone());
                    let done =
                        blocking::run(cx, move || gate::run(&core, Path::new(&run_repo), id));
                    crate::spawn(cx, async move |cx| {
                        let done = done.await;
                        cx.update(|cx| crate::invalidate::checked(cx, &scope, &repo));
                        me.update(cx, |s, cx| {
                            s.gate_op = None;
                            if done.is_ok() && !s.cancelled {
                                s.acted(Act::Gate(check), cx);
                            }
                        })
                        .ok();
                        let result = done.map(|r| {
                            let path = serde_json::json!(repo);
                            let log = serde_json::json!(r.log_id);
                            serde_json::json!({
                                "passed": r.exit_code == Some(0),
                                "exitCode": r.exit_code,
                                "summary": r.summary,
                                "logPath": r.log_path.display().to_string(),
                                "logQuery": format!(
                                    "{{ repo(path: {path}) {{ gateLog(id: {log}) {{ text nextOffset }} }} }}"
                                ),
                            })
                        });
                        _ = said.send(result.map_err(|e| e.to_string()));
                    })
                    .detach();
                })
            }
            Call::Act(Act::Council(c)) => {
                who.may(&Act::Council(c.clone()))?;
                Box::new(move |cx| {
                    let Some(me) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = crate::council::launch::start(cx, me, *c);
                    cx.spawn(async move |_| _ = said.send(done.await)).detach();
                })
            }
            Call::Act(Act::Assemble(act)) => {
                let (ws, id) = who
                    .workset
                    .filter(|_| who.can.contains(&"assemble"))
                    .ok_or("Only a named session's chat can assemble it.")?;
                Box::new(move |cx| {
                    let Some(me) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = crate::workset::assembly::start(cx, me, ws, id, act);
                    cx.spawn(async move |_| _ = said.send(done.await)).detach();
                })
            }
            Call::Act(Act::Work(act)) => {
                who.may(&Act::Work(act.clone()))?;
                Box::new(move |cx| {
                    let Some(me) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = work::start(cx, me, act);
                    cx.spawn(async move |_| _ = said.send(done.await)).detach();
                })
            }
            Call::Act(Act::Loop(plan)) => {
                who.may(&Act::Loop(plan.clone()))?;
                Box::new(move |cx| {
                    let Some(me) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = plan_loop::start(cx, me, plan);
                    cx.spawn(async move |_| _ = said.send(done.await)).detach();
                })
            }
            Call::Act(Act::ResumeLoop(act)) => {
                who.may(&Act::ResumeLoop(act.clone()))?;
                Box::new(move |cx| {
                    let Some(me) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = plan_loop::resume(cx, me, act);
                    cx.spawn(async move |_| _ = said.send(done.await)).detach();
                })
            }
            Call::Act(Act::StopLoop(act)) => {
                who.may(&Act::StopLoop(act.clone()))?;
                Box::new(move |cx| {
                    let Some(me) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = plan_loop::stop_plan(cx, me, act);
                    cx.spawn(async move |_| _ = said.send(done.await)).detach();
                })
            }
            Call::Act(Act::ReportStep(report)) => {
                who.may(&Act::ReportStep(report.clone()))?;
                Box::new(move |cx| {
                    let result = me
                        .upgrade()
                        .ok_or_else(|| "The session is gone.".to_string())
                        .and_then(|me| me.update(cx, |s, cx| plan_loop::report(s, cx, report)));
                    _ = said.send(result);
                })
            }
            Call::Act(Act::Mission(proposal)) => {
                who.may(&Act::Mission(proposal.clone()))?;
                Box::new(move |cx| {
                    let Some(me) = me.upgrade() else {
                        let _ = said.send(Err("The mission conversation is gone.".into()));
                        return;
                    };
                    let done = mission::propose(cx, me, proposal);
                    cx.spawn(async move |_| {
                        let _ = said.send(done.await);
                    })
                    .detach();
                })
            }
            Call::Act(Act::Finish(act)) => {
                who.may(&Act::Finish(act.clone()))?;
                let (ws, id) = who.workset.clone().ok_or("Only a mission can do that.")?;
                Box::new(move |cx| {
                    if Workspace::get(cx).id() != Some(ws.as_str()) {
                        let text = "Waiting for the owner to finish this session when its workspace is open.";
                        me.update(cx, |s, _| s.note(text.into())).ok();
                        Activity::global(cx).update(cx, |a, cx| {
                            let notice = Notice {
                                signal: Some(ToastSignal::Wait),
                                title: "A session wants to finish".into(),
                                body: Some(text.into()),
                                ..Notice::default()
                            };
                            a.notify(notice, cx);
                        });
                    }
                    let answer = crate::finish::propose(cx, me, ws, id, act);
                    cx.spawn(async move |_| {
                        _ = said.send(match answer.await {
                            Ok(Ok(())) => Ok(serde_json::json!("finished")),
                            Ok(Err(why)) => Err(why),
                            Err(_) => Err(
                                "The owner declined or cancelled; the session is not finished."
                                    .into(),
                            ),
                        });
                    })
                    .detach();
                })
            }
            Call::Act(Act::FinishSession(act)) => {
                who.may(&Act::FinishSession(act.clone()))?;
                let (ws, id) = who
                    .workset
                    .clone()
                    .ok_or("Only a named session's chat can finish the session.")?;
                Box::new(move |cx| {
                    let Some(me) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = crate::finish::finish_session(cx, me, ws, id, act);
                    cx.spawn(async move |_| _ = said.send(done.await)).detach();
                })
            }
            Call::Act(Act::Jira(act)) => {
                who.may(&Act::Jira(act.clone()))?;
                Box::new(move |cx| {
                    let Some(me) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = crate::jira::act(cx, me, act, true);
                    cx.spawn(async move |_| _ = said.send(done.await)).detach();
                })
            }
            Call::Act(Act::Tracker(act)) => {
                who.may(&Act::Tracker(act.clone()))?;
                Box::new(move |cx| {
                    let Some(me) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = crate::jira::act(cx, me, act, false);
                    cx.spawn(async move |_| _ = said.send(done.await)).detach();
                })
            }
            Call::Act(act @ (Act::Track(_) | Act::Name(_))) => {
                who.may(&act)?;
                let (ws, id) = who.workset.clone().ok_or("Only a mission can do that.")?;
                let read =
                    matches!(&act, Act::Track(e) if e.items.is_empty() && e.remove.is_empty());
                Box::new(move |cx| {
                    let done = match &act {
                        Act::Track(_) if read => {
                            let core = crate::core(cx).clone();
                            blocking::run(cx, move || {
                                sessions::tasks::list(&core, &ws, &id).map(|t| serde_json::json!(t))
                            })
                        }
                        Act::Track(edit) => {
                            let edit = edit.clone();
                            let done = crate::workset::tasks::apply(cx, ws, id, move |c, w, s| {
                                sessions::tasks::edit(c, w, s, &edit)
                            });
                            cx.spawn(async move |_| done.await.map(|t| serde_json::json!(t)))
                        }
                        Act::Name(n) => {
                            let (core, name) = (crate::core(cx).clone(), n.name.clone());
                            let scope = ScopeId::local(ws.clone());
                            let done = blocking::run(cx, move || {
                                sessions::name_mission(&core, &ws, &id, &name)
                            });
                            crate::spawn_or(
                                cx,
                                || Err(crate::app_closed()),
                                async move |cx| {
                                    let name = done.await?;
                                    cx.update(|cx| crate::workset::publish(&scope, None, cx));
                                    Ok(serde_json::json!(name))
                                },
                            )
                        }
                        _ => unreachable!("matched above"),
                    };
                    crate::spawn(cx, async move |cx| {
                        let done = done.await;
                        if done.is_ok() && !read {
                            me.update(cx, |s, cx| s.acted(act, cx)).ok();
                        }
                        _ = said.send(done.map_err(|e| e.to_string()));
                    })
                    .detach();
                })
            }
            Call::Act(mut act @ (Act::Send(_) | Act::Watch(_) | Act::Title(_))) => {
                who.may(&act)?;
                Box::new(move |cx| {
                    let Some(session) = me.upgrade() else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let (id, scope, defaults) = {
                        let s = session.read(cx);
                        (s.id.clone(), s.workspace.clone(), s.repos(cx))
                    };
                    let Some(id) = id else {
                        _ = said.send(Err("The session is gone.".into()));
                        return;
                    };
                    let done = match &mut act {
                        Act::Send(m) => inbox::send(cx, &id, m),
                        Act::Watch(w) => {
                            Task::ready(inbox::watch_in(cx, &id, &scope, &who, Some(&defaults), w))
                        }
                        Act::Title(t) => retitle(id, t.title.clone(), cx),
                        _ => unreachable!("matched above"),
                    };
                    crate::spawn(cx, async move |cx| {
                        let done = done.await;
                        if done.is_ok() {
                            me.update(cx, |s, cx| s.acted(act, cx)).ok();
                        }
                        _ = said.send(
                            done.map(serde_json::Value::String)
                                .map_err(|e| e.to_string()),
                        );
                    })
                    .detach();
                })
            }
            Call::Act(act) => {
                who.may(&act)?;
                Box::new(move |cx| {
                    me.update(cx, |s, cx| s.acted(act, cx)).ok();
                    _ = said.send(Ok("Recorded.".into()));
                })
            }
        };
        let job = Box::new(move |cx: &mut App| {
            if let Some(repos) = repos {
                caller.update(cx, |s, cx| s.scope(repos, cx)).ok();
            }
            job(cx);
        });
        let gone = || "Detached closed before it answered".to_string();
        tx.unbounded_send(job).map_err(|_| gone())?;
        loop {
            match answer.recv_timeout(Duration::from_secs(1)) {
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) if backend::call_ended() => {
                    return Err("The agent exited before the call finished".into());
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => return Err(gone()),
                Ok(done) => return done,
            }
        }
    };
    tools::server_with(role, plugin_host, answer)
}

/// A session's stream, as jobs for its entity; `id` is a resume's until `Opened` says it.
fn events(
    me: WeakEntity<Session>,
    mut id: Option<String>,
    tx: mpsc::UnboundedSender<Job>,
) -> Events {
    Box::new(move |e| {
        if let Event::Opened(o) = &e {
            id = Some(o.id.clone());
        }
        let (me, id) = (me.clone(), id.clone());
        let _ = tx.unbounded_send(Box::new(move |cx| deliver(cx, &me, id, e)));
    })
}

/// Hands `e` to its session, even a gone one's id leaving `open` on its `Closed` or `Exited`.
fn deliver(cx: &mut App, me: &WeakEntity<Session>, id: Option<String>, e: Event) {
    let open = match &e {
        Event::Opened(_) => Some(true),
        Event::Closed | Event::Exited(_) => Some(false),
        _ => None,
    };
    if let (Some(open), Some(id)) = (open, id) {
        let ids = &mut cx.global_mut::<Sessions>().open;
        _ = if open {
            ids.insert(id)
        } else {
            ids.remove(&id)
        };
    }
    me.update(cx, |s, cx| s.on(e, cx)).ok();
    if open == Some(true) {
        history_changed(cx);
    }
    if open == Some(false) {
        wake(cx);
    }
}

/// Starts the resumes that waited; one whose id is still loading or open waits on.
fn wake(cx: &mut App) {
    let sessions = cx.global_mut::<Sessions>();
    for (id, ready) in &mut sessions.terminal {
        if !sessions.open.contains(id)
            && !sessions.loading.contains(id)
            && let Some(ready) = ready.take()
        {
            _ = ready.send(());
        }
    }
    let waiting = std::mem::take(&mut sessions.waiting);
    for s in waiting.iter().filter_map(WeakEntity::upgrade) {
        s.update(cx, |s, cx| s.start(cx));
    }
}

pub fn reserve_terminal(id: &str, cx: &mut App) -> Option<oneshot::Receiver<()>> {
    let std::collections::hash_map::Entry::Vacant(slot) =
        cx.global_mut::<Sessions>().terminal.entry(id.into())
    else {
        return None;
    };
    let (tx, rx) = oneshot::channel();
    slot.insert(Some(tx));
    wake(cx);
    Some(rx)
}

pub fn release_terminal(id: &str, cx: &mut App) {
    cx.global_mut::<Sessions>().terminal.remove(id);
    history_changed(cx);
    wake(cx);
}

/// The cause an agent's exit gives its session.
fn crashed(x: &Exit) -> String {
    let code = x.code.map_or("a signal".into(), |c| format!("code {c}"));
    let last = x.stderr.trim().lines().last().unwrap_or_default();
    format!("The agent exited with {code}. {last}")
}

struct Started {
    backend: &'static dyn Backend,
    session: Box<dyn backend::Session>,
    access: Access,
    watch: Vec<trust::Watch>,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Access {
    trusted: bool,
    trees: Vec<Tree>,
    dirs: Vec<String>,
    repos: Option<Vec<RepoInfo>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Tree {
    path: String,
    fingerprint: String,
    key: String,
    trusted: bool,
}

struct AssemblyChange {
    op: Option<blocking::QueryId>,
    paths: Vec<String>,
    interrupted: bool,
}

impl Access {
    /// Whether `found` brings no settings the agent was not trusted with: the same key, or a trusted one.
    fn settled(&self, found: &Self) -> bool {
        self.repos == found.repos
            && self.trees.len() == found.trees.len()
            && (self.trees.iter().zip(&found.trees))
                .all(|(a, b)| a.path == b.path && (a.key == b.key || b.trusted))
    }

    fn assembly_change(&self, found: &Self, paths: &[String], complete: bool) -> bool {
        let existing = self.repos.as_deref().unwrap_or_default();
        if paths.iter().any(|p| existing.iter().any(|r| r.path == *p)) {
            return false;
        }
        let mut prior = found.clone();
        let added = |path: &str| paths.iter().any(|p| p == path);
        if complete
            && paths
                .iter()
                .any(|p| !found.trees.iter().any(|t| t.path == *p))
        {
            return false;
        }
        if let Some(repos) = &mut prior.repos {
            repos.retain(|r| !added(&r.path));
        }
        prior.trees.retain(|t| !added(&t.path));
        prior.dirs.retain(|path| !added(path));
        prior == *self
    }
}

struct Room {
    owner: (String, String),
    worker: Option<Worker>,
}

#[derive(Clone)]
enum Worker {
    Brief,
    Step(String),
}

#[derive(Default)]
struct OpenOpts {
    seat: Option<Seat>,
    repos: Option<Vec<RepoInfo>>,
    workset: Option<(String, String)>,
    worker: Option<Worker>,
    plugins: PluginFilter,
}

impl Session {
    /// Starts a session, or resumes the past session `past`, with its kind's host tools.
    pub fn open(spec: Spec, past: Option<String>, cx: &mut App) -> Entity<Session> {
        Session::open_as(spec, past, None, cx)
    }

    pub fn open_scoped(
        spec: Spec,
        past: Option<String>,
        repos: Vec<RepoInfo>,
        cx: &mut App,
    ) -> Entity<Session> {
        Self::open_scoped_with_plugins(spec, past, repos, PluginFilter::default(), cx)
    }

    pub(crate) fn open_scoped_with_plugins(
        spec: Spec,
        past: Option<String>,
        repos: Vec<RepoInfo>,
        plugins: PluginFilter,
        cx: &mut App,
    ) -> Entity<Session> {
        Self::open_with(
            spec,
            past,
            OpenOpts {
                repos: Some(repos),
                plugins,
                ..OpenOpts::default()
            },
            cx,
        )
    }

    pub fn open_in_workset(
        spec: Spec,
        past: Option<String>,
        repos: Vec<RepoInfo>,
        owner: (String, String),
        cx: &mut App,
    ) -> Entity<Session> {
        Self::open_in_workset_with_plugins(spec, past, repos, owner, PluginFilter::default(), cx)
    }

    pub(crate) fn open_in_workset_with_plugins(
        mut spec: Spec,
        past: Option<String>,
        repos: Vec<RepoInfo>,
        owner: (String, String),
        plugins: PluginFilter,
        cx: &mut App,
    ) -> Entity<Session> {
        let workset = (spec.kind == backend::Kind::Chat).then_some(owner);
        spec.session_chat = workset.as_ref().is_some_and(|(ws, id)| {
            sessions::chat_owner(crate::core(cx), &spec.repo) == Some((ws.as_str(), id.as_str()))
        });
        Self::open_with(
            spec,
            past,
            OpenOpts {
                repos: Some(repos),
                workset,
                plugins,
                ..OpenOpts::default()
            },
            cx,
        )
    }

    /// `open` for a council participant in its seat.
    pub fn open_as(
        spec: Spec,
        past: Option<String>,
        seat: Option<Seat>,
        cx: &mut App,
    ) -> Entity<Session> {
        Self::open_with(
            spec,
            past,
            OpenOpts {
                seat,
                ..OpenOpts::default()
            },
            cx,
        )
    }

    pub(crate) fn open_council(
        spec: Spec,
        past: Option<String>,
        seat: Seat,
        scope: &ScopeId,
        cx: &mut App,
    ) -> Entity<Session> {
        let owner = (scope.workspace.clone(), sessions::MAIN.to_owned());
        Self::open_with(
            spec,
            past,
            OpenOpts {
                seat: Some(seat),
                workset: Some(owner),
                ..OpenOpts::default()
            },
            cx,
        )
    }

    pub fn plugin_filter(&self) -> PluginFilter {
        self.plugin_filter.read().unwrap().clone()
    }

    pub fn set_plugin_filter(&mut self, filter: PluginFilter) {
        *self.plugin_filter.write().unwrap() = filter;
    }

    pub(crate) fn worker_plugins(&self, requested: Option<&[String]>) -> PluginFilter {
        self.plugin_filter().narrowed(requested)
    }

    /// Stays closed and notifies when its transcript or read error is ready.
    pub fn past(mut spec: Spec, id: String, cx: &mut App) -> Entity<Session> {
        spec.tools = None;
        let read = transcript(
            spec.provider,
            spec.repo.clone(),
            id.clone(),
            |updates| {
                let (mut items, mut whole, mut tools) = (vec![], 0, HashMap::new());
                for update in updates {
                    record(&mut items, &mut whole, &mut tools, update);
                }
                items
            },
            cx,
        );
        cx.new(|cx| {
            let who = Identity::of(spec.kind, &spec.repo);
            let workspace = Workspace::get(cx).local_id().clone();
            let backend = configured(spec.provider, cx);
            let mut s = Self::new(spec, Some(id), who, None, workspace, backend);
            s.state = State::Ended(End::Closed);
            s.task(cx, async move |this, cx| {
                let read = read.await;
                this.update(cx, |s, cx| {
                    match read {
                        Ok(items) => {
                            s.history = items.len();
                            prompt_rows::splice(&mut s.prompt_rows, 0, 0, items.len());
                            s.items.splice(0..0, items);
                            s.structure_rev += 1;
                            s.reindex_tools(0);
                        }
                        Err(e) => s.fail(e.to_string()),
                    }
                    cx.notify();
                })
                .ok();
            });
            s
        })
    }

    pub(crate) fn project_items(
        &mut self,
        items: Transcript,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let change = items.apply(&mut self.items, &mut self.mirrored_revision)?;
        self.note_change(change);
        cx.notify();
        Ok(())
    }

    pub fn structure_rev(&self) -> u64 {
        self.structure_rev
    }

    pub fn last_item_rev(&self) -> u64 {
        self.last_item_rev
    }

    pub(super) fn push_item(&mut self, item: Item) {
        self.items.push(item);
        self.structure_rev += 1;
    }

    fn note_change(&mut self, change: ItemChange) {
        match change {
            ItemChange::None => {}
            ItemChange::LastDelta => self.last_item_rev += 1,
            ItemChange::Structural => self.structure_rev += 1,
        }
    }

    pub fn entry_id(&self) -> &str {
        &self.entry_id
    }

    pub(crate) fn runtime_generation(&self) -> Option<&str> {
        self.runtime_generation.as_deref()
    }

    pub fn workspace(&self) -> &ScopeId {
        &self.workspace
    }

    pub fn prompt_state(&self, receipt: &str) -> Option<PromptState> {
        self.prompt_states.get(receipt).copied()
    }

    pub fn prompt_state_at(&self, item: usize) -> Option<PromptState> {
        self.prompt_state(self.prompt_rows.get(&item)?)
    }

    pub fn is_mirror(&self) -> bool {
        !self.workspace.is_local()
    }

    pub fn is_waiting(&self) -> bool {
        if self.is_mirror() {
            self.items.iter().any(|item| {
                matches!(
                    item,
                    Item::Ask {
                        answer: Answer::Waiting,
                        ..
                    }
                )
            })
        } else {
            !self.replies.is_empty()
        }
    }

    pub fn queued_text(&self) -> Vec<&str> {
        if self.is_mirror() {
            self.mirrored_queue
                .iter()
                .map(|(text, _)| text.as_str())
                .collect()
        } else {
            self.pending_prompts()
                .map(|p| p.prompt.text.as_str())
                .collect()
        }
    }

    pub fn queued(&self) -> Vec<(String, Vec<Chip>)> {
        if self.is_mirror() {
            self.mirrored_queue.clone()
        } else {
            self.pending_prompts()
                .map(|p| (p.prompt.text.clone(), p.prompt.chips()))
                .collect()
        }
    }

    pub fn is_steering(&self) -> bool {
        self.steering.is_some()
    }

    fn pending_prompts(&self) -> impl Iterator<Item = &Submission> {
        self.steering
            .iter()
            .map(|pending| &pending.submission)
            .chain(&self.queue)
    }

    pub fn is_passive(&self) -> bool {
        self._held.is_none()
    }

    pub fn append_transcript(&mut self, updates: Vec<Update>, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        self.whole = self.items.len();
        for update in updates {
            let change = record(&mut self.items, &mut self.whole, &mut self.tools, update);
            self.note_change(change);
        }
        cx.notify();
    }

    #[cfg(any(test, feature = "testutil"))]
    pub fn test_session(spec: Spec, cx: &mut App) -> Entity<Session> {
        cx.new(|cx| {
            let who = Identity::of(spec.kind, &spec.repo);
            let workspace = Workspace::get(cx).local_id().clone();
            let backend = configured(spec.provider, cx);
            let mut s = Self::new(spec, None, who, None, workspace, backend);
            s.state = State::Running;
            s
        })
    }

    #[cfg(any(test, feature = "testutil"))]
    pub fn record_test_update(&mut self, update: Update, cx: &mut Context<Self>) {
        let change = record(&mut self.items, &mut self.whole, &mut self.tools, update);
        self.note_change(change);
        cx.notify();
    }

    pub fn discard_replayed(&mut self) {
        if self.is_mirror() {
            return;
        }
        let history = std::mem::take(&mut self.history);
        let notes = self
            .items
            .drain(..history)
            .filter(|i| matches!(i, Item::Note(_) | Item::Error(_)))
            .collect::<Vec<_>>();
        let removed = history - notes.len();
        self.whole = self.whole.saturating_sub(removed);
        if let Some(pending) = &mut self.steering {
            pending.at = pending.at.saturating_sub(removed);
        }
        prompt_rows::splice(&mut self.prompt_rows, 0, history, notes.len());
        self.items.splice(0..0, notes);
        self.structure_rev += 1;
        self.tools.clear();
        self.reindex_tools(0);
    }

    fn open_with(
        mut spec: Spec,
        past: Option<String>,
        opts: OpenOpts,
        cx: &mut App,
    ) -> Entity<Session> {
        let OpenOpts {
            seat,
            repos,
            workset,
            worker,
            plugins: plugin_filter,
        } = opts;
        let s = cx.new(|cx| {
            let workspace = Workspace::global(cx);
            let scope = workset.as_ref().map_or_else(
                || workspace.read(cx).local_id().clone(),
                |(ws, _)| ScopeId::local(ws.clone()),
            );
            let workset = workset.filter(|(_, id)| id != sessions::MAIN);
            let mut who = seat
                .as_ref()
                .map_or_else(|| Identity::of(spec.kind, &spec.repo), |s| s.who.clone());
            if let Some(worker) = &worker {
                who = Identity::fix();
                if matches!(worker, Worker::Step(_)) {
                    who.can = &["proc", "report_step"];
                }
            } else if workset.is_some() {
                who.can = match spec.session_chat {
                    true => &[
                        "proc",
                        "define",
                        "gate",
                        "send",
                        "watch",
                        "council",
                        "assemble",
                        "work",
                        "loop",
                        "resume_loop",
                        "stop_loop",
                        "track",
                        "name",
                        "mission",
                        "finish",
                        "finish_session",
                        "title",
                        "jira",
                        "tracker",
                        "forge",
                    ],
                    false => &[
                        "proc",
                        "define",
                        "gate",
                        "send",
                        "watch",
                        "council",
                        "assemble",
                        "work",
                        "loop",
                        "resume_loop",
                        "stop_loop",
                        "finish_session",
                        "title",
                        "jira",
                        "tracker",
                        "forge",
                    ],
                };
            }
            let core = (workset.is_some() && worker.is_none()).then(|| crate::core(cx).clone());
            let repos = if spec.session_chat {
                vec![]
            } else {
                repos.unwrap_or_else(|| who.repos_in(&scope, cx).to_vec())
            };
            workspace.update(cx, |w, cx| {
                for repo in &repos {
                    w.hold_in(&scope, &repo.path, cx);
                }
            });
            let entity_id = cx.entity_id();
            let held = cx.on_release(move |s: &mut Session, cx| {
                crate::keep_awake::session_active(cx, entity_id, false);
                s.cancel_plugins();
                s.interrupt_run(cx);
                if !s.replies.is_empty() {
                    waiting::asks_removed(cx, s.replies.keys().map(String::as_str));
                }
                let repos = s.who.repos.take().unwrap_or_default();
                workspace.update(cx, |w, _| {
                    for repo in &repos {
                        w.release_in(&s.workspace, &repo.path);
                    }
                });
            });
            who.repos = Some(repos);
            who.workset = workset;
            let allow_plugins =
                spec.kind == backend::Kind::Chat && who.council.is_none() && who.subject.is_none();
            let plugin_filter = Arc::new(RwLock::new(plugin_filter));
            let plugin_cancel = Arc::new(Mutex::new(Cancel::default()));
            let tx = cx.global::<Sessions>().tx.clone();
            let plugins = allow_plugins.then(|| {
                let workspace = (!scope.workspace.is_empty()).then(|| scope.workspace.clone());
                Arc::new(SessionPlugins {
                    core: crate::core(cx).clone(),
                    workspace,
                    filter: plugin_filter.clone(),
                    cancel: plugin_cancel.clone(),
                    me: cx.weak_entity(),
                    tx: tx.clone(),
                }) as Arc<dyn tools::PluginHost>
            });
            spec.tools = Some(host_tools(who.clone(), cx.weak_entity(), tx, core, plugins));
            let backend = configured(spec.provider, cx);
            let mut s = Self::new(spec, past, who, seat, scope, backend);
            s.plugin_filter = plugin_filter;
            s.plugin_cancel = plugin_cancel;
            s.worker = worker;
            if matches!(s.worker, Some(Worker::Step(_))) {
                cx.observe(&crate::settings::Settings::global(cx), |s, _, _| {
                    _ = s.changed.unbounded_send(());
                })
                .detach();
            }
            s._held = Some(held);
            s.start(cx);
            s
        });
        let all = &mut cx.global_mut::<Sessions>().all;
        all.retain(|s| s.upgrade().is_some());
        all.push(s.downgrade());
        cx.observe(&s, |s, cx| {
            let live = s.read(cx);
            let active =
                !matches!(live.state, State::Ended(_)) && (live.busy() || !live.replies.is_empty());
            let sampling = live.is_working() && live.process_tree().is_some();
            let worker = live.is_worker();
            crate::keep_awake::session_active(cx, s.entity_id(), active);
            if worker {
                inbox::changed(cx);
            }
            if sampling {
                resources::watch(cx);
            }
        })
        .detach();
        s
    }

    fn new(
        spec: Spec,
        id: Option<String>,
        who: Identity,
        seat: Option<Seat>,
        workspace: ScopeId,
        backend: &'static dyn Backend,
    ) -> Self {
        let (changed, changes) = mpsc::unbounded();
        Self {
            entry_id: backend::random(),
            runtime_generation: None,
            mirrored_revision: 0,
            mirrored_queue: vec![],
            mirrored_worker: false,
            mirrored_turn_began_ms: None,
            mirrored_metrics: None,
            mirrored_resources: None,
            mirrored_limits_support: false,
            mirrored_recovering: false,
            blocks: backend.caps().blocks,
            backend,
            workspace,
            spec,
            who,
            seat,
            worker: None,
            worker_scope: None,
            plugin_filter: Arc::new(RwLock::new(PluginFilter::default())),
            plugin_cancel: Arc::new(Mutex::new(Cancel::default())),
            step_tree: None,
            tokens: 0,
            failure: None,
            state: State::Starting,
            items: vec![],
            structure_rev: 0,
            last_item_rev: 0,
            id,
            config: vec![],
            usage: None,
            cost: None,
            version: None,
            models: vec![],
            commands: None,
            account: None,
            tasks: vec![],
            parts: vec![],
            limits: None,
            lacks: vec![],
            history: 0,
            queue: VecDeque::new(),
            steering: None,
            prompt_states: BTreeMap::new(),
            prompt_rows: BTreeMap::new(),
            kept: vec![],
            images: false,
            unsent: None,
            returned: None,
            refused: false,
            picked: vec![],
            open: None,
            access: Access::default(),
            rules: vec![],
            replies: HashMap::new(),
            assembly: None,
            assembly_resume: None,
            gate_op: None,
            turn: None,
            last_run: None,
            ending: None,
            finishing: false,
            cancelled: false,
            whole: 0,
            tools: HashMap::new(),
            done: false,
            woken: false,
            wake_pending: false,
            wake_due: None,
            restarts: vec![],
            restart_at: None,
            resume: false,
            resume_at: None,
            retry_at: None,
            retries: 0,
            wake_counted: false,
            changed,
            changes: Some(changes),
            _watch: vec![],
            _held: None,
            _tasks: vec![],
            hidden: false,
            hibernation: None,
            wake_retry: None,
            wake_retries: 0,
        }
    }

    /// Starts or resumes the session; a resume of an id still loading or open waits for that to
    /// end, so no earlier close can follow it.
    fn start(&mut self, cx: &mut Context<Self>) {
        if self.state != State::Starting {
            return;
        }
        let (core, me, past) = (crate::core(cx).clone(), cx.weak_entity(), self.id.clone());
        let g = cx.global_mut::<Sessions>();
        if let Some(id) = &past
            && (g.open.contains(id) || g.terminal.contains_key(id) || !g.loading.insert(id.clone()))
        {
            return g.waiting.push(me);
        }
        let spec = Spec {
            exit_guard: self.spec.exit_guard.take(),
            ..self.spec.clone()
        };
        let (tx, changed) = (g.tx.clone(), self.changed.clone());
        let accept = self.accept();
        let room = self.room();
        let workspace = (self.workspace.is_local() && !self.workspace.workspace.is_empty())
            .then(|| self.workspace.workspace.clone());
        let plugin_skills = self.who.allows_plugin_skills() && spec.kind == backend::Kind::Chat;
        blocking::run(cx, move || {
            let backend = backend_for(&core, spec.provider);
            let starting = me.clone();
            let _ = tx.unbounded_send(Box::new(move |cx| {
                let _ = starting.update(cx, |s, _| s.backend = backend);
            }));
            let mut events = events(me.clone(), past.clone(), tx.clone());
            let provider = spec.provider.id;
            let mut account = None;
            let quota_tx = tx.clone();
            let owner = (past.is_none() && spec.kind == backend::Kind::Chat).then_some(provider);
            let repo = spec.repo.clone();
            let state = core.clone();
            let share_me = me.clone();
            let events = Box::new(move |mut event| {
                let mut share = None;
                let saved = match &event {
                    Event::Opened(opened) if backend.caps_for(spec.provider).limits => {
                        account.clone_from(&opened.account);
                        Some(quota::select(&state, provider, account.as_ref()))
                    }
                    Event::Update(Update::Limits {
                        windows,
                        before_turn,
                    }) if !windows.is_empty() => {
                        match quota::record(&state, provider, account.as_ref(), windows) {
                            Ok(previous) => {
                                if !before_turn {
                                    share = Some(LimitShare::between(&previous, windows));
                                }
                                Some(Ok(()))
                            }
                            Err(error) => Some(Err(error)),
                        }
                    }
                    _ => None,
                };
                if let Some(saved) = saved {
                    let _ = quota_tx.unbounded_send(Box::new(move |cx| match saved {
                        Ok(()) => crate::invalidate::limits_changed(cx),
                        Err(error) => Activity::global(cx).update(cx, |a, cx| {
                            a.say(
                                format!("Could not save {provider} limits: {error}"),
                                true,
                                cx,
                            )
                        }),
                    }));
                }
                if let Some(share) = share {
                    let session = share_me.clone();
                    let _ = quota_tx.unbounded_send(Box::new(move |cx| {
                        let _ = session.update(cx, |s, _| {
                            if let Some(turn) = &mut s.turn {
                                for entry in share {
                                    turn.metrics.add_limit_share(entry);
                                }
                            }
                        });
                    }));
                }
                if let (Some(provider), Event::Opened(o)) = (owner, &mut event)
                    && let Err(error) = chat_index::created_in(&state, &o.id, provider, Some(&repo))
                {
                    let note = format!("Could not save chat ownership: {error}");
                    o.note = Some(
                        o.note
                            .take()
                            .map_or_else(|| note.clone(), |was| format!("{was}\n{note}")),
                    );
                }
                events(event);
            });
            let started = start(
                &core,
                backend,
                spec.clone(),
                past.as_deref(),
                events,
                accept,
                (room, workspace, plugin_skills),
            );
            let started = started.map(|mut s| {
                s.watch = s
                    .access
                    .trees
                    .iter()
                    .filter_map(|tree| {
                        let changed = changed.clone();
                        trust::watch(Path::new(&tree.path), spec.provider.trust, move || {
                            let _ = changed.unbounded_send(());
                        })
                        .ok()
                    })
                    .collect();
                s
            });
            let _ = tx.unbounded_send(Box::new(move |cx| {
                // A gone session drops `started` here, which sends its close before the id is free.
                me.update(cx, |s, cx| s.started(started, cx)).ok();
                if let Some(id) = past {
                    cx.global_mut::<Sessions>().loading.remove(&id);
                    wake(cx);
                }
            }));
        })
        .detach();
    }

    /// Takes the started session in, unless it ended meanwhile: dropped, it closes.
    fn started(&mut self, started: Result<Started>, cx: &mut Context<Self>) {
        if self.state != State::Starting {
            return;
        }
        let s = match started {
            Ok(s) => s,
            Err(e) => {
                let why = e.to_string();
                self.fail(why.clone());
                return self.close(End::Failed(why), cx);
            }
        };
        self.backend = s.backend;
        self.blocks = s.backend.caps().blocks;
        self.open = Some(s.session);
        self.spec.trusted = s.access.trusted;
        self.spec.extra_dirs.clone_from(&s.access.dirs);
        if let Some(repos) = &s.access.repos {
            self.scope(repos.clone(), cx);
        }
        self.access = s.access;
        // Its `Opened` may come before this or after.
        if self.version.is_some() {
            self.ready(cx);
        }
        cx.notify();
        if matches!(self.state, State::Ended(_)) {
            return;
        }
        self._watch = s.watch;
        let Some(mut changes) = self.changes.take() else {
            return;
        };
        // One recheck at a time, for every change that came while one ran.
        self.task(cx, async move |this, cx| {
            while changes.next().await.is_some() {
                while changes.try_recv().is_ok() {}
                let Ok(found) = this.update(cx, |s, cx| {
                    let (core, spec) = (crate::core(cx).clone(), s.spec.clone());
                    let (accept, room) = (s.accept(), s.room());
                    blocking::run(cx, move || {
                        access(&core, &spec, accept.as_deref(), room.as_ref())
                    })
                }) else {
                    return;
                };
                let found = found.await;
                if this.update(cx, |s, cx| s.recheck(found.ok(), cx)).is_err() {
                    return;
                }
            }
        });
    }

    fn room(&self) -> Option<Room> {
        self.who
            .workset
            .clone()
            .filter(|_| self.spec.session_chat || self.worker.is_some())
            .map(|owner| Room {
                owner,
                worker: self.worker.clone(),
            })
    }

    fn accept(&self) -> Option<String> {
        match &self.seat {
            None => Some(self.spec.repo.clone()),
            Some(s) => s.accept.clone(),
        }
    }

    fn scope(&mut self, repos: Vec<RepoInfo>, cx: &mut Context<Self>) {
        let old = self.who.repos.replace(repos).unwrap_or_default();
        let new = self.who.repos.as_deref().unwrap_or_default();
        let mut added = vec![];
        Workspace::global(cx).update(cx, |w, cx| {
            for r in &old {
                if !new.iter().any(|n| n.path == r.path) {
                    w.release_in(&self.workspace, &r.path);
                }
            }
            for r in new {
                if !old.iter().any(|n| n.path == r.path) {
                    w.hold_in(&self.workspace, &r.path, cx);
                    added.push(r.path.clone());
                }
            }
        });
        for path in added {
            if crate::repo::Repo::get_in(cx, &self.workspace, &path)
                .is_some_and(|r| r.status.is_none())
            {
                crate::invalidate::status_in(cx, &self.workspace, &path).detach();
            }
        }
        cx.notify();
    }

    /// The config option's current value: `model`, `mode`, `effort`.
    pub fn option(&self, id: &str) -> Option<&str> {
        let c = self.config.iter().find(|c| c.id == id)?;
        Some(&c.value)
    }

    pub fn configured_mode(&self) -> Option<&str> {
        if self.woken {
            Some(&self.spec.mode)
        } else {
            self.option("mode")
        }
    }

    /// Whether the plan's limits are known, or will not be.
    pub fn limits_settled(&self) -> bool {
        self.limits.is_some() || self.lacks.contains(&Piece::Limits) || !self.supports_limits()
    }

    pub fn supports_limits(&self) -> bool {
        if self.is_mirror() {
            self.mirrored_limits_support
        } else {
            self.backend.caps_for(self.spec.provider).limits
        }
    }

    /// Started: idle, its history before it, the settings picked meanwhile applied and a queued
    /// prompt sent.
    fn ready(&mut self, cx: &mut Context<Self>) {
        (self.state, self.history) = (State::Idle, self.items.len());
        if self.workspace.is_local() && self.who.council.is_none() {
            crate::hooks::session_started(
                &self.workspace.workspace,
                &self.spec.repo,
                self.id.as_deref(),
                self.who.workset.as_ref().map(|(_, id)| id.as_str()),
                self.spec.provider.id,
                self.is_worker(),
                cx,
            );
        }
        for setting in std::mem::take(&mut self.picked) {
            let _ = self.set(setting);
        }
        let resume = take(&mut self.resume);
        let assembly = self.assembly_resume.take();
        if assembly
            .as_ref()
            .is_some_and(|expected| expected != &self.access)
        {
            self.return_queue();
            self.close(End::Trust, cx);
            return;
        }
        if let Some(at) = self.resume_at {
            self.wait_for_reset(at, self.wake_due == Some(Wake::Retry), cx);
        } else if let Some(p) = self.queue.pop_front() {
            self.submit(p, cx);
        } else if assembly.is_some() {
            self.push_item(Item::User(CONTINUE_ASSEMBLY.into()));
            self.prepare_prompt(Prompt::from(CONTINUE_ASSEMBLY).into(), true, cx);
        } else if resume {
            self.go_on(cx);
        }
        if self.wake_due != Some(Wake::Retry)
            && self
                .id
                .as_deref()
                .is_some_and(|id| inbox::pending_report(cx, id))
        {
            self.wake_due = Some(Wake::Report);
        }
        if let Some(why) = self.wake_due.take() {
            self.wake(why, cx);
        }
        self.arm_hibernation(cx);
    }

    /// A turn runs, waits for the session to start, or comes after a crash's restart.
    pub fn busy(&self) -> bool {
        self.state == State::Running
            || self.steering.is_some()
            || !self.queue.is_empty()
            || !self.mirrored_queue.is_empty()
            || self.recovering()
            || self.mirrored_recovering
    }

    fn recovering(&self) -> bool {
        self.restart_at.is_some()
            || self.resume
            || self.resume_at.is_some()
            || self.retry_at.is_some()
            || self.assembly_resume.is_some()
    }

    /// The crashed agent's backoff is over: its chat or worker reopens the conversation.
    pub fn restart_due(&self, cx: &App) -> bool {
        self.restart_at
            .is_some_and(|at| cx.background_executor().now() >= at)
    }

    /// A chat or `work` worker the owner left to run by itself in Auto or Full: it goes on after
    /// a crash or a limit. A plan step's retries are the loop's.
    fn unattended(&self) -> bool {
        matches!(Mode::parse(&self.spec.mode), Some(Mode::Auto | Mode::Full))
            && self.seat.is_none()
            && self.spec.kind == backend::Kind::Chat
            && !matches!(self.worker, Some(Worker::Step(_)))
    }

    pub fn is_working(&self) -> bool {
        self.state == State::Running || !self.tasks.is_empty()
    }

    fn process_tree(&self) -> Option<detached_core::os::ProcessTree> {
        self.open.as_ref()?.process_tree()
    }

    pub fn quiet(&self) -> bool {
        !self.busy() && !self.is_waiting() && self.tasks.is_empty() && self.wake_due.is_none()
    }

    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        self.hidden = !visible;
        self.arm_hibernation(cx);
    }

    fn arm_hibernation(&mut self, cx: &mut Context<Self>) {
        if !self.hidden || self.state != State::Idle || self.id.is_none() || !self.quiet() {
            self.hibernation = None;
        } else if self.hibernation.is_none() {
            self.hibernation = Some(crate::spawn_entity(cx, async |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_secs(30 * 60))
                    .await;
                this.update(cx, |s, cx| s.close(End::Hibernated, cx)).ok();
            }));
        }
    }

    pub fn wake_requested(&self) -> bool {
        self.wakeable_end() && self.wake_due.is_some() && self.restart_at.is_none()
    }

    fn wakeable_end(&self) -> bool {
        matches!(
            self.state,
            State::Ended(End::Hibernated | End::Failed(_) | End::Crashed(_))
        )
    }

    /// Goes on from the ended `previous`: a wake it got meanwhile, its restarts and, when it
    /// was to restart, its queue and cut turn.
    pub fn take_over(&mut self, previous: &Entity<Self>, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        previous.update(cx, |s, cx| {
            if s.wakeable_end() {
                self.wake_due = s.wake_due.take();
            }
            self.restarts = take(&mut s.restarts);
            if s.restart_at.take().is_some() {
                self.queue.append(&mut s.queue);
                self.resume = take(&mut s.resume);
                self.assembly_resume = s.assembly_resume.take();
                self.resume_at = s.resume_at.take();
            }
            cx.notify();
        });
    }

    /// Waits for the limit's reset at `at` on the wall clock, which goes on while the host
    /// sleeps, then goes on with the turn.
    fn wait_for_reset(&mut self, at: u64, retry_wake: bool, cx: &mut Context<Self>) {
        self.unwake();
        self.resume_at = Some(at);
        self.note(format!(
            "The turn will continue when the limit resets at {}.",
            detached_core::limits::reset_time(at)
        ));
        self.task(cx, async move |this, cx| {
            loop {
                let left = at.saturating_sub(council_record::now().max(0) as u64);
                if left == 0 {
                    break;
                }
                let wait = Duration::from_millis(left).min(Duration::from_secs(60));
                cx.background_executor().timer(wait).await;
                if this
                    .read_with(cx, |s, _| s.resume_at != Some(at))
                    .unwrap_or(true)
                {
                    return;
                }
            }
            this.update(cx, |s, cx| {
                if s.resume_at == Some(at) && s.state == State::Idle {
                    s.resume_at = None;
                    if retry_wake {
                        s.next_turn(cx);
                        s.arm_hibernation(cx);
                    } else {
                        s.go_on(cx);
                    }
                    cx.notify();
                }
            })
            .ok();
        });
    }

    /// Tries a turn that failed on a passing API error again after a growing wait: the wake of a
    /// woken turn, else a go-on. An owner's prompt in the meantime replaces it.
    fn retry_later(&mut self, wake: bool, cx: &mut Context<Self>) {
        let delay = RETRY_AFTER[self.retries];
        self.retries += 1;
        let at = cx.background_executor().now() + delay;
        self.retry_at = Some(at);
        let when = council_record::now().max(0) as u64 + delay.as_millis() as u64;
        self.note(format!(
            "The provider's API failed. The turn is tried again at {}.",
            detached_core::limits::reset_time(when)
        ));
        self.task(cx, async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |s, cx| {
                if s.retry_at != Some(at) || s.state != State::Idle {
                    return;
                }
                s.retry_at = None;
                if wake {
                    s.next_turn(cx);
                    s.arm_hibernation(cx);
                } else {
                    s.go_on(cx);
                }
                cx.notify();
            })
            .ok();
        });
        cx.notify();
    }

    /// Starts a turn by itself to go on after a crash or a limit's reset.
    fn go_on(&mut self, cx: &mut Context<Self>) {
        self.push_item(Item::User(CONTINUE.into()));
        self.begin(Prompt::from(CONTINUE).into(), cx);
    }

    /// After a crash in Auto or Full, a chat or worker gets a new session on its conversation
    /// after a backoff, up to `RESTARTS` times in `RESTART_WINDOW`.
    fn restart_later(&mut self, cut: bool, cx: &mut Context<Self>) {
        if !self.unattended() || self.id.is_none() || self.cancelled || self.ending.is_some() {
            return;
        }
        let now = cx.background_executor().now();
        self.restarts
            .retain(|at| now.duration_since(*at) < RESTART_WINDOW);
        if self.restarts.len() >= RESTARTS {
            return self.note(format!(
                "The agent exited {RESTARTS} times in {} minutes, so it stays stopped.",
                RESTART_WINDOW.as_secs() / 60
            ));
        }
        self.restarts.push(now);
        let delay = Duration::from_secs(5 << (self.restarts.len() - 1));
        (self.restart_at, self.resume) = (Some(now + delay), cut);
        self.note(format!("The agent restarts in {} s.", delay.as_secs()));
        self.task(cx, async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        });
    }

    /// The repos the session snapshots: its own, or each one of its workspace in its folder.
    pub fn repos(&self, cx: &App) -> Vec<String> {
        let all = self.who.repos_in(&self.workspace, cx);
        if self.spec.session_chat || !self.spec.session_repos.is_empty() {
            return all.iter().map(|r| r.path.clone()).collect();
        }
        if all.iter().any(|r| r.path == self.spec.repo) {
            return vec![self.spec.repo.clone()];
        }
        let folder = Path::new(&self.spec.repo);
        let inside = all
            .iter()
            .filter(|r| Path::new(&r.path).starts_with(folder));
        let inside: Vec<String> = inside.map(|r| r.path.clone()).collect();
        match inside.is_empty() {
            true => vec![self.spec.repo.clone()],
            false => inside,
        }
    }

    /// Starts a turn: the trust check and the worktrees' snapshots first, then the prompt. While the
    /// session starts, the prompt waits for it.
    pub fn prompt(&mut self, text: String, cx: &mut Context<Self>) {
        self.prompt_parts(text.into(), cx);
    }

    /// `prompt` with attachments.
    pub fn prompt_parts(&mut self, prompt: Prompt, cx: &mut Context<Self>) {
        self.submit(prompt.into(), cx);
    }

    pub(crate) fn submit(&mut self, submission: Submission, cx: &mut Context<Self>) {
        if self.is_mirror() || self.worker.is_some() {
            return;
        }
        if let Some(id) = &submission.receipt {
            self.prompt_states.insert(id.clone(), PromptState::Queued);
        }
        if self.can_reinsert() {
            let steer_now = self.queue.is_empty();
            self.queue.push_back(submission);
            if steer_now {
                self.steer_next(cx);
            }
            return cx.notify();
        }
        if self.open.is_none() || self.state != State::Idle {
            let _ = self.return_prompt(submission);
            return cx.notify();
        }
        if let Some(id) = &self.id {
            inbox::user_turn(cx, id);
        }
        self.retries = 0;
        self.record_prompt(&submission, self.items.len());
        self.begin(submission, cx);
    }

    fn record_prompt(&mut self, submission: &Submission, at: usize) {
        let prompt = &submission.prompt;
        let mut rows = Vec::new();
        if !prompt.text.is_empty() {
            rows.push(Item::User(prompt.text.clone()));
        }
        if !prompt.parts.is_empty() {
            rows.push(Item::Attached(prompt.chips()));
        }
        if rows.is_empty() {
            return;
        }
        let count = rows.len();
        prompt_rows::splice(&mut self.prompt_rows, at, 0, count);
        if let Some(id) = &submission.receipt {
            self.prompt_rows.insert(at + count - 1, id.clone());
        }
        self.items.splice(at..at, rows);
        self.structure_rev += 1;
        if at <= self.whole {
            self.whole += count;
        }
        self.reindex_tools(at);
    }

    fn steer_next(&mut self, cx: &mut Context<Self>) {
        if !self.step_active()
            || self.steering.is_some()
            || !self.backend.caps().steer
            || self.assembly.is_some()
            // An answer can end or move the session: what is typed meanwhile waits for the next turn.
            || !self.replies.is_empty()
        {
            return;
        }
        let (Some(open), Some(submission)) = (&self.open, self.queue.front()) else {
            return;
        };
        let (tx, rx) = oneshot::channel();
        if !matches!(
            open.steer(
                &submission.prompt,
                Box::new(move |outcome| {
                    let _ = tx.send(outcome);
                })
            ),
            Ok(true)
        ) {
            return;
        }
        let at = self.items.len();
        // Later stream chunks belong after this prompt, even if they arrive before its receipt.
        self.whole = at;
        self.steering = self.queue.pop_front().map(|submission| Steering {
            submission,
            at,
            return_on_rejection: false,
            returned: VecDeque::new(),
        });
        self.task(cx, async move |this, cx| {
            let outcome = rx.await.unwrap_or(backend::SteerOutcome::Unknown);
            this.update(cx, |s, cx| s.steered(outcome, cx)).ok();
        });
    }

    fn steered(&mut self, outcome: backend::SteerOutcome, cx: &mut Context<Self>) {
        use backend::SteerOutcome::*;

        let Some(mut pending) = self.steering.take() else {
            return;
        };
        let submission = pending.submission;
        match outcome {
            Accepted | Unknown => {
                self.record_prompt(&submission, pending.at.min(self.items.len()));
                if let Some(id) = submission.receipt {
                    let state = if matches!(outcome, Accepted) {
                        PromptState::Sent
                    } else {
                        PromptState::Unconfirmed
                    };
                    self.prompt_states.insert(id, state);
                }
                if matches!(outcome, Unknown) {
                    self.note(
                        "Delivery of the message to the active turn could not be confirmed.".into(),
                    );
                } else {
                    if let Some(id) = self.id.as_deref().filter(|_| !self.cancelled) {
                        inbox::user_turn(cx, id);
                    }
                    self.steer_next(cx);
                }
            }
            Rejected if pending.return_on_rejection => {
                pending.returned.push_front(submission);
            }
            Rejected => self.queue.push_front(submission),
        }
        self.return_submissions(pending.returned);
        if self.state == State::Idle && self.resume_at.is_none() {
            self.next_turn(cx);
            self.arm_hibernation(cx);
        }
        cx.notify();
    }

    pub fn worker_outcome(&self) -> detached_core::inbox::WorkerOutcome {
        use detached_core::inbox::WorkerOutcome;
        let stop = self.items.iter().rev().find_map(|item| match item {
            Item::End { stop, .. } => Some(*stop),
            _ => None,
        });
        match stop.flatten() {
            _ if self.cancelled => WorkerOutcome::Cancelled,
            Some(StopReason::EndTurn) => WorkerOutcome::Completed,
            Some(StopReason::Cancelled) => WorkerOutcome::Cancelled,
            _ => WorkerOutcome::Failed,
        }
    }

    pub fn is_worker(&self) -> bool {
        self.worker.is_some() || self.mirrored_worker
    }

    /// A woken turn keeps the owner's Auto or Full while the agent runs in it, otherwise it asks.
    fn wake_mode(&self) -> Mode {
        match Mode::parse(&self.spec.mode) {
            Some(m @ (Mode::Auto | Mode::Full)) if self.option("mode") == Some(m.as_str()) => m,
            _ => Mode::Ask,
        }
    }

    /// New messages: an idle session takes a woken turn in `wake_mode`, a busy one once idle.
    pub(crate) fn wake(&mut self, why: Wake, cx: &mut Context<Self>) {
        if self.is_mirror() || self.worker.is_some() {
            return;
        }
        if self.wakeable_end() {
            self.wake_due = self.wake_due.max(Some(why));
            return cx.notify();
        }
        if self.state != State::Idle
            || self.pending_prompts().next().is_some()
            || self.resume_at.is_some()
            || self.retry_at.is_some()
        {
            if self.state == State::Ended(End::Trust) {
                self.note(TRUST_WAKE.into());
            } else if !matches!(self.state, State::Ended(_)) {
                self.wake_due = self.wake_due.max(Some(why));
            }
            return;
        }
        let Some(id) = self.id.clone().filter(|_| self.open.is_some()) else {
            self.wake_due = self.wake_due.max(Some(why));
            return;
        };
        let why = self.wake_due.take().map_or(why, |due| due.max(why));
        let id = &id;
        let why = match why {
            Wake::Retry if inbox::pending_report(cx, id) => Wake::Message,
            Wake::Retry => {
                self.unwake();
                return cx.notify();
            }
            why => why,
        };
        if !inbox::unread(cx, id) {
            return self.unwake();
        }
        let mode = self.wake_mode();
        if !inbox::spend(cx, id, why, mode) {
            self.note(inbox::HELD.into());
            self.unwake();
            return cx.notify();
        }
        self.wake_counted = inbox::counts(why, mode);
        (self.state, self.woken, self.cancelled) = (State::Running, true, false);
        self.reset_plugin_cancel();
        self.hibernation = None;
        self.confirm_wake(mode, true, cx);
    }

    fn confirm_wake(&mut self, mode: Mode, can_retry: bool, cx: &mut Context<Self>) {
        let Some(o) = &self.open else { return };
        let (ack, answer) = oneshot::channel();
        let tx = cx.global::<Sessions>().tx.clone();
        let confirmed: backend::SettingAck = Box::new(move |result| {
            // Apply the backend's config update before starting the turn.
            let _ = tx.unbounded_send(Box::new(move |_| _ = ack.send(result)));
        });
        if self.option("mode") == Some(mode.as_str()) {
            confirmed(Ok(()));
        } else if let Err(e) = o.set_with_ack(Setting::Mode(mode.as_str().into()), Some(confirmed))
        {
            self.fail(format!("The wake could not set its mode: {e}"));
            return self.wake_cancelled(cx);
        }
        self.wake_pending = true;
        let timeout = cx.background_executor().timer(WAKE_MODE_TIMEOUT);
        self.task(cx, async move |this, cx| {
            let result = match select(answer, timeout).await {
                Either::Left((Ok(result), _)) => Some(result),
                _ => None,
            };
            this.update(cx, |s, cx| s.wake_confirmed(result, mode, can_retry, cx))
                .ok();
        });
        cx.notify();
    }

    fn wake_confirmed(
        &mut self,
        result: Option<std::result::Result<(), String>>,
        mode: Mode,
        can_retry: bool,
        cx: &mut Context<Self>,
    ) {
        if !std::mem::take(&mut self.wake_pending) {
            return;
        }
        if let Some(end) = self.ending.take() {
            return self.close(end, cx);
        }
        match result {
            None => {
                if let Some(o) = &self.open {
                    o.abandon_setting_ack();
                }
                if can_retry && !self.cancelled {
                    return self.confirm_wake(mode, false, cx);
                }
                if !self.cancelled {
                    self.note("The agent did not confirm the wake mode after two attempts. The message is still in the inbox.".into());
                }
                self.wake_cancelled(cx);
            }
            Some(Ok(())) if !self.cancelled && self.option("mode") == Some(mode.as_str()) => {
                self.wake_retries = 0;
                self.push_item(Item::Woken);
                self.begin(Prompt::from(inbox::WAKE).into(), cx);
            }
            Some(result) => {
                if let Err(why) = result {
                    self.fail(format!("The wake could not set its mode: {why}"));
                } else if !self.cancelled {
                    self.fail("The agent changed mode before the wake could start.".into());
                }
                self.wake_cancelled(cx);
            }
        }
    }

    /// After the last woken turn: the owner's mode back, then what the owner picked meanwhile.
    fn unwake(&mut self) {
        if !std::mem::take(&mut self.woken) {
            return;
        }
        let picked = std::mem::take(&mut self.picked);
        let mode = picked.iter().any(|s| matches!(s, Setting::Mode(_)));
        let back = (!mode && self.spec.mode != self.wake_mode().as_str())
            .then(|| Setting::Mode(self.spec.mode.clone()));
        for setting in back.into_iter().chain(picked) {
            if let Err(e) = self.set(setting) {
                self.fail(format!("Not set after the woken turns: {e}"));
            }
        }
    }

    fn begin(&mut self, prompt: Submission, cx: &mut Context<Self>) {
        self.prepare_prompt(prompt, false, cx);
    }

    fn prepare_prompt(&mut self, prompt: Submission, assembly: bool, cx: &mut Context<Self>) {
        (self.state, self.cancelled, self.done) = (State::Running, false, false);
        self.reset_plugin_cancel();
        (self.resume_at, self.retry_at) = (None, None);
        self.hibernation = None;
        let core = crate::core(cx).clone();
        let (spec, was) = (self.spec.clone(), self.access.clone());
        let repos = match self.seat {
            Some(_) => vec![],
            None => self.repos(cx),
        };
        let (accept, room) = (self.accept(), self.room());
        let ws = self.workspace.workspace.clone();
        let ready = blocking::run(cx, move || {
            let moved = match access(&core, &spec, accept.as_deref(), room.as_ref()) {
                Ok(found) => found != was,
                Err(_) => room.is_some(),
            };
            let repos = was
                .repos
                .map_or(repos, |repos| repos.into_iter().map(|r| r.path).collect());
            let snap = |r: String| match api::snapshot_if_present(&core, &r) {
                Ok(Some(t)) => Some((Ok(t), r)),
                Ok(None) => None,
                Err(e) => Some((Err(e), r)),
            };
            (!moved).then(|| {
                let settings = core.get_settings();
                let trees = repos
                    .into_iter()
                    .filter(|r| Path::new(r).join(".git").exists())
                    .filter(|r| !knowledge::is_read_only_in(&settings, &ws, Path::new(r), None))
                    .filter_map(snap)
                    .collect();
                PreparedTurn { trees }
            })
        });
        self.task(cx, async move |this, cx| {
            let ready = ready.await;
            this.update(cx, |s, cx| s.send(ready, prompt, assembly, cx))
                .ok();
        });
        cx.notify();
    }

    /// Sends the prompt once the turn's snapshots are taken; None when the trust files moved.
    fn send(
        &mut self,
        ready: Option<PreparedTurn>,
        submission: Submission,
        assembly: bool,
        cx: &mut Context<Self>,
    ) {
        if assembly && self.cancelled && self.ending.is_none() && ready.is_some() {
            self.retract(&submission);
            return self.wake_cancelled(cx);
        }
        let end = match (ready, self.ending.take()) {
            (None, _) => Some(End::Trust),
            (Some(_), Some(end)) => Some(end),
            (Some(_), None) if self.worker.is_some() && self.cancelled => Some(End::Closed),
            (Some(_), None) if self.woken && self.cancelled => {
                return self.wake_cancelled(cx);
            }
            (Some(ready), None) => return self.prompted(ready, submission, assembly, cx),
        };
        if !self.woken && self.worker.is_none() {
            self.retract(&submission);
            if !assembly && let Some(prompt) = self.return_prompt(submission) {
                (self.unsent, self.kept) = (Some(prompt.text), prompt.parts);
            }
        }
        self.close(end.unwrap_or(End::Closed), cx);
    }

    fn wake_cancelled(&mut self, cx: &mut Context<Self>) {
        self.state = State::Idle;
        self.reset_plugin_cancel();
        self.wake_due = None;
        self.return_queue();
        self.unwake();
        let retry = !self.cancelled && self.wake_retries < WAKE_RETRIES;
        if let Some(id) = self
            .id
            .clone()
            .filter(|id| retry && inbox::pending_report(cx, id))
        {
            self.wake_retries += 1;
            self.wake_retry = Some(crate::spawn_entity(cx, async move |this, cx| {
                cx.background_executor().timer(WAKE_RETRY).await;
                this.update(cx, |s, cx| {
                    s.wake_retry = None;
                    if inbox::pending_report(cx, &id) {
                        s.wake(Wake::Report, cx);
                    }
                })
                .ok();
            }));
        }
        self.arm_hibernation(cx);
        cx.notify();
    }

    /// Takes the prompt's items back out; a note may have come after them, as a trust's.
    fn retract(&mut self, submission: &Submission) {
        let prompt = &submission.prompt;
        let user = !prompt.text.is_empty();
        let at = match &submission.receipt {
            Some(receipt) => {
                prompt_rows::first(&self.prompt_rows, receipt, user && !prompt.parts.is_empty())
            }
            None => self.items.iter().rposition(|i| match i {
                Item::User(t) => user && *t == prompt.text,
                Item::Attached(_) => !user,
                _ => false,
            }),
        };
        if let Some(i) = at {
            let attached = matches!(self.items.get(i + 1), Some(Item::Attached(_)));
            let count = 1 + usize::from(user && attached);
            self.items.drain(i..i + count);
            self.structure_rev += 1;
            prompt_rows::splice(&mut self.prompt_rows, i, count, 0);
            self.reindex_tools(i);
        }
    }

    fn prompted(
        &mut self,
        ready: PreparedTurn,
        submission: Submission,
        assembly: bool,
        cx: &mut Context<Self>,
    ) {
        let prompt = &submission.prompt;
        let Some(o) = self.open.as_ref().filter(|_| self.state == State::Running) else {
            if submission.receipt.is_some() {
                self.retract(&submission);
            }
            let _ = self.return_prompt(submission);
            return cx.notify();
        };
        let began = cx.background_executor().now();
        let scope = self.worker_scope.take();
        let sent = if self.woken {
            o.prompt_in_mode(prompt, self.wake_mode())
        } else {
            o.prompt(prompt)
        };
        if sent.is_ok() && self.cancelled {
            o.cancel();
        }
        match sent {
            Ok(()) => {
                if let Some(id) = submission.receipt {
                    self.prompt_states.insert(id, PromptState::Sent);
                }
                let mut starts = vec![];
                for (tree, repo) in ready.trees {
                    match tree {
                        Ok(t) => starts.push((repo, t)),
                        Err(e) => {
                            self.fail(format!("No snapshot of {} for this turn: {e}", name(&repo)))
                        }
                    }
                }
                self.turn = Some(ActiveTurn {
                    began,
                    began_ms: council_record::now(),
                    starts,
                    metrics: Metrics::default(),
                    model_choice: self.option("model").map(String::from),
                    reported: None,
                    cost: None,
                    scope,
                });
            }
            Err(e) => {
                self.state = State::Idle;
                self.reset_plugin_cancel();
                if !self.woken {
                    self.retract(&submission);
                    if !assembly {
                        self.queue.push_front(submission);
                    }
                }
                self.return_queue();
                self.fail(format!("The prompt did not reach the agent: {e}"));
                self.unwake();
            }
        }
        self.arm_hibernation(cx);
        cx.notify();
    }

    fn return_prompt(&mut self, submission: Submission) -> Option<Prompt> {
        match submission.receipt {
            Some(id) => {
                self.prompt_states.insert(id, PromptState::Returned);
                None
            }
            None => Some(submission.prompt),
        }
    }

    pub fn unqueue(&mut self, i: usize, cx: &mut Context<Self>) -> Option<Prompt> {
        if self.is_mirror() {
            return None;
        }
        let queue_index = i.checked_sub(usize::from(self.is_steering()))?;
        let p = self.queue.remove(queue_index)?;
        cx.notify();
        self.return_prompt(p)
    }

    pub fn take_queued(
        &mut self,
        key: u64,
        removed: bool,
        cx: &mut Context<Self>,
    ) -> Option<Submission> {
        let index = self
            .queue
            .iter()
            .position(|submission| submission.queue_key == key)?;
        let submission = self.queue.remove(index)?;
        if removed && let Some(receipt) = &submission.receipt {
            self.prompt_states
                .insert(receipt.clone(), PromptState::Returned);
        }
        cx.notify();
        Some(submission)
    }

    pub(crate) fn can_reinsert(&self) -> bool {
        matches!(self.state, State::Starting | State::Running)
            || self.resume_at.is_some()
            || self.steering.is_some()
    }

    pub fn send_mode(&self) -> SendMode {
        if !self.can_reinsert() {
            return SendMode::Send;
        }
        let steers = if self.is_mirror() {
            self.state == State::Running
                && self.mirrored_queue.is_empty()
                && !self.is_waiting()
                && self.backend.caps().steer
        } else {
            self.step_active()
                && self.steering.is_none()
                && self.queue.is_empty()
                && self.backend.caps().steer
                && self.assembly.is_none()
                && self.replies.is_empty()
        };
        if steers {
            SendMode::Steer
        } else {
            SendMode::Queue
        }
    }

    pub(crate) fn reinsert_queued(&mut self, submission: Submission, cx: &mut Context<Self>) {
        if let Some(receipt) = &submission.receipt {
            self.prompt_states
                .insert(receipt.clone(), PromptState::Queued);
        }
        let index = self
            .queue
            .iter()
            .position(|p| p.queue_key > submission.queue_key)
            .unwrap_or(self.queue.len());
        self.queue.insert(index, submission);
        self.steer_next(cx);
        cx.notify();
    }

    fn return_queue(&mut self) {
        let queued = std::mem::take(&mut self.queue);
        if let Some(pending) = &mut self.steering {
            pending.return_on_rejection = true;
            pending.returned.extend(queued);
        } else {
            self.return_submissions(queued);
        }
    }

    fn return_submissions(&mut self, queued: VecDeque<Submission>) {
        let all: Vec<_> = queued
            .into_iter()
            .filter_map(|p| self.return_prompt(p))
            .collect();
        if !all.is_empty() {
            self.returned = Some(
                all.iter()
                    .map(|p| p.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n\n"),
            );
            self.kept = all.into_iter().flat_map(|p| p.parts).collect();
        }
    }

    /// Cancels the running turn and returns the queued prompts.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        (self.wake_due, self.restart_at, self.resume_at) = (None, None, None);
        (self.retry_at, self.retries) = (None, 0);
        self.resume = false;
        self.assembly_resume = None;
        self.assembly = None;
        self.return_queue();
        cx.notify();
        let (Some(o), State::Running) = (&self.open, &self.state) else {
            return;
        };
        self.cancel_plugins();
        if self.turn.is_some() {
            o.cancel();
        }
        self.cancelled = true;
        self.drop_replies(cx);
    }

    fn reset_plugin_cancel(&self) {
        *self.plugin_cancel.lock().unwrap() = Cancel::default();
    }

    fn cancel_plugins(&self) {
        self.plugin_cancel
            .lock()
            .unwrap()
            .store(true, Ordering::SeqCst);
    }

    /// Answers the permission request `id`; `Always` also allows its key from now on,
    /// without the agent hearing more than an allow.
    pub fn answer(&mut self, id: &str, answer: Answer, cx: &mut Context<Self>) -> Result<()> {
        if matches!(answer, Answer::Waiting | Answer::Auto) {
            return Err(Error::Other("An ask cannot be answered that way.".into()));
        }
        if !self.replies.contains_key(id) {
            return Err(Error::Other("The ask is no longer waiting.".into()));
        }
        let Some(Item::Ask {
            answer: a,
            questions,
            ..
        }) = ask_mut(&mut self.items, id)
        else {
            return Err(Error::Other("The ask is no longer waiting.".into()));
        };
        if !questions.is_empty() && matches!(answer, Answer::Once | Answer::Always) {
            return Err(Error::Other(
                "This ask takes answers to its questions.".into(),
            ));
        }
        let Some((reply, key)) = self.replies.remove(id) else {
            return Err(Error::Other("The ask is no longer waiting.".into()));
        };
        *a = answer;
        if answer == Answer::Always {
            self.rules.extend(key);
        }
        reply.send(match answer {
            Answer::Once | Answer::Always => backend::Answer::Allow,
            Answer::Rejected => backend::Answer::Reject,
            Answer::Waiting | Answer::Gone | Answer::Auto => backend::Answer::Cancel,
        });
        waiting::asks_removed(cx, [id]);
        cx.notify();
        Ok(())
    }

    /// The host rule key that `Answer::Always` allows for the waiting ask `id`.
    pub fn ask_rule(&self, id: &str) -> Option<&str> {
        self.replies.get(id)?.1.as_deref()
    }

    /// When the running turn began; the turn a Council launch belongs to.
    pub fn turn_at(&self) -> Option<Instant> {
        self.turn.as_ref().map(|t| t.began)
    }

    pub fn turn_began_ms(&self) -> Option<i64> {
        self.turn
            .as_ref()
            .map(|t| t.began_ms)
            .or(self.mirrored_turn_began_ms)
    }

    pub fn turn_metrics(&self) -> Option<&Metrics> {
        self.turn
            .as_ref()
            .map(|t| &t.metrics)
            .or(self.mirrored_metrics.as_ref())
    }

    pub fn last_run(&self) -> Option<&TurnRecord> {
        self.last_run.as_deref()
    }

    /// Whether the turn that began at `at` still runs, uncancelled.
    pub(crate) fn same_turn(&self, at: Option<Instant>) -> bool {
        !self.cancelled && self.turn_at() == at
    }

    pub(crate) fn assembling(&self) -> bool {
        self.assembly.is_some()
    }

    pub(crate) fn start_assembly(&mut self, op: blocking::QueryId, paths: Vec<String>) {
        self.assembly = Some(AssemblyChange {
            op: Some(op),
            paths,
            interrupted: false,
        });
    }

    pub(crate) fn finish_assembly(&mut self, op: u64, at: Instant, succeeded: bool) {
        if self
            .assembly
            .as_ref()
            .and_then(|a| a.op.as_ref())
            .map(|a| a.id)
            != Some(op)
        {
            return;
        }
        if self.same_turn(Some(at))
            && succeeded
            && let Some(assembly) = &mut self.assembly
        {
            assembly.op = None;
        } else {
            self.assembly = None;
        }
        _ = self.changed.unbounded_send(());
    }

    fn step_active(&self) -> bool {
        self.ending.is_none() && !self.cancelled && self.turn.is_some()
    }

    /// Whether the chat's mode lets its agent start workers, loops and Councils without asking.
    pub(crate) fn free(&self) -> bool {
        matches!(
            self.option("mode").and_then(Mode::parse),
            Some(Mode::Auto | Mode::Full)
        )
    }

    /// Asks the user to allow an action, or in a free mode allows it at once and keeps its card.
    pub(crate) fn ask_action(
        &mut self,
        tool: Tool,
        always: Option<String>,
        reply: backend::Reply,
        cx: &mut Context<Self>,
    ) {
        if !self.free() || self.cancelled {
            return self.ask_user(tool, always, reply, cx);
        }
        self.push_item(Item::Ask {
            id: backend::random(),
            tool,
            answer: Answer::Auto,
            always: None,
            questions: vec![],
        });
        reply.send(backend::Answer::Allow);
        cx.notify();
    }

    pub(crate) fn ask_user(
        &mut self,
        tool: Tool,
        always: Option<String>,
        reply: backend::Reply,
        cx: &mut Context<Self>,
    ) {
        if self.cancelled {
            return;
        }
        let id = backend::random();
        self.replies.insert(id.clone(), (reply, None));
        self.index_ask(&id, &tool, false, cx);
        self.push_item(Item::Ask {
            id,
            tool,
            answer: Answer::Waiting,
            always,
            questions: vec![],
        });
        cx.notify();
    }

    /// Answers the ask `id` with one string per question.
    pub fn answer_questions(
        &mut self,
        id: &str,
        answers: BTreeMap<String, String>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if !self.replies.contains_key(id) {
            return Err(Error::Other("The ask is no longer waiting.".into()));
        }
        let Some(Item::Ask {
            answer, questions, ..
        }) = ask_mut(&mut self.items, id)
        else {
            return Err(Error::Other("The ask is no longer waiting.".into()));
        };
        if questions.is_empty() {
            return Err(Error::Other("This ask has no questions.".into()));
        }
        if questions
            .iter()
            .any(|q| answers.get(&q.question).is_none_or(|a| a.trim().is_empty()))
            || answers
                .keys()
                .any(|key| !questions.iter().any(|q| &q.question == key))
        {
            return Err(Error::Other("Answer each of the ask's questions.".into()));
        }
        let Some((reply, _)) = self.replies.remove(id) else {
            return Err(Error::Other("The ask is no longer waiting.".into()));
        };
        *answer = Answer::Once;
        reply.send(backend::Answer::Answers(answers));
        waiting::asks_removed(cx, [id]);
        cx.notify();
        Ok(())
    }

    /// Switches the model, effort or mode, at once or, while the session starts or woken turns
    /// run, once that is over; its new value comes as a config update. A model with `auto` takes it back when it was asked for.
    pub fn set(&mut self, setting: Setting) -> Result<()> {
        if self.is_mirror() {
            return Err(Error::Other("The session belongs to a remote host.".into()));
        }
        if matches!(self.worker, Some(Worker::Step(_)))
            && matches!(&setting, Setting::Mode(mode) if Mode::parse(mode) != Some(Mode::Full))
        {
            return Err(Error::Other("Plan steps run in orchestrator mode.".into()));
        }
        if self.state == State::Starting || self.woken {
            self.picked.push(setting);
            return Ok(());
        }
        let o = self
            .open
            .as_ref()
            .ok_or(Error::Other("The session is not open".into()))?;
        if let Err(e) = o.set(setting.clone()) {
            self.note(e.to_string());
            self.refused = true;
            return Err(e);
        }
        match setting {
            Setting::Model(m) => {
                let auto = Model::find(&self.models, &m).is_some_and(|m| m.auto);
                if self.spec.mode == AUTO
                    && auto
                    && let Err(e) = o.set(Setting::Mode(AUTO.into()))
                {
                    self.note(e.to_string());
                    self.refused = true;
                    return Err(e);
                }
            }
            Setting::Mode(m) => self.spec.mode = m,
            Setting::Effort(_) => {}
        }
        Ok(())
    }

    pub(crate) fn can_stop_tasks(&self) -> bool {
        self.backend.caps().stop_task
    }

    pub fn stop_task(&self, id: &str) {
        if let Some(o) = &self.open {
            o.stop_task(id);
        }
    }

    /// Ends the session and the CLI it ran on.
    pub fn end(&mut self, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        self.close(End::Closed, cx);
    }

    /// Cancels the running turn and ends the session once the turn has listed its changes; at
    /// once when idle.
    pub fn cancel_and_end(&mut self, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        if self.is_worker() && self.restart_at.is_some() {
            self.cancelled = true;
        }
        self.wind_up(End::Closed, cx);
    }

    pub(crate) fn set_finishing(&mut self, finishing: bool) {
        self.finishing = finishing;
        if !finishing {
            let _ = self.changed.unbounded_send(());
        }
    }

    pub(crate) fn end_after_turn(&mut self, cx: &mut Context<Self>) {
        self.finishing = false;
        if self.state == State::Running {
            self.ending = Some(End::Closed);
        } else {
            self.close(End::Closed, cx);
        }
    }

    fn wind_up(&mut self, end: End, cx: &mut Context<Self>) {
        if self.state == State::Running {
            self.ending = Some(end);
            self.cancel(cx);
        } else {
            self.close(end, cx);
        }
    }

    fn close(&mut self, end: End, cx: &mut Context<Self>) {
        if matches!(self.state, State::Ended(_)) {
            if self.restart_at.take().is_some() {
                self.assembly_resume = None;
                self.resume = false;
                self.resume_at = None;
                self.wake_due = None;
                self.return_queue();
                cx.notify();
            }
            return;
        }
        if self.state == State::Starting && self.version.is_some() {
            // An opened backend can replay before startup finishes.
            self.items
                .retain(|i| matches!(i, Item::Note(_) | Item::Error(_)));
            self.tools.clear();
            self.prompt_rows.clear();
            self.whole = 0;
        }
        if end == End::Trust && self.assembly_resume.is_none() {
            let note = if self.spec.session_chat {
                "The session's checkouts or agent settings changed. The next turn will reopen the chat."
            } else {
                TRUST_CHANGED
            };
            self.note(note.into());
        }
        if let Some(pending) = &mut self.steering {
            pending.return_on_rejection = true;
        }
        self.cancel_plugins();
        self.drop_replies(cx);
        self.assembly = None;
        drop(self.spec.exit_guard.take());
        self.wake_pending = false;
        if self.restart_at.is_none() {
            self.assembly_resume = None;
            self.wake_due = None;
            self.resume_at = None;
            self.retry_at = None;
            self.resume = false;
        }
        if let Some(o) = self.open.take()
            && self.turn.is_some()
        {
            o.cancel();
        }
        match end {
            End::Trust if self.assembly_resume.is_some() => {}
            End::Closed | End::Trust => {
                if self.unsent.is_none() {
                    while let Some(p) = self.queue.pop_front() {
                        if let Some(p) = self.return_prompt(p) {
                            (self.unsent, self.kept) = (Some(p.text), p.parts);
                            break;
                        }
                    }
                }
                self.queue.retain(|p| {
                    if let Some(id) = &p.receipt {
                        self.prompt_states.insert(id.clone(), PromptState::Returned);
                        false
                    } else {
                        true
                    }
                });
            }
            _ if self.restart_at.is_some() => {}
            _ => self.return_queue(),
        }
        self.interrupt_run(cx);
        self._watch.clear();
        let finishing = self.finishing;
        self.ending = None;
        self.finishing = false;
        self.tasks.clear();
        self.hibernation = None;
        let reason = match &end {
            End::Closed => Some("closed"),
            End::Failed(_) => Some("failed"),
            End::Crashed(_) => Some("crashed"),
            _ => None,
        };
        self.state = State::Ended(end);
        if self.workspace.is_local()
            && self.who.council.is_none()
            && !finishing
            && let Some(reason) = reason
        {
            crate::hooks::session_finished(
                &self.workspace.workspace,
                Some(&self.spec.repo),
                self.id.as_deref(),
                self.who.workset.as_ref().map(|(_, id)| id.as_str()),
                Some(reason),
                None,
                cx,
            );
        }
        cx.notify();
    }

    /// Takes the new files in as the ones the agent started with; what it loaded stays.
    fn settle(&mut self, found: Access) {
        let (trusted, dirs) = (self.access.trusted, take(&mut self.access.dirs));
        self.access = Access {
            trusted,
            dirs,
            ..found
        };
    }

    /// A trust file changed: new items that are not trusted cancel the turn and end the session,
    /// unless the backend blocks every path that moved; then the turn goes on and its end re-hash
    /// ends it.
    fn recheck(&mut self, found: Option<Access>, cx: &mut Context<Self>) {
        if self.finishing {
            return;
        }
        if matches!(self.worker, Some(Worker::Step(_))) {
            if self.state != State::Starting && self.ending.is_none() {
                match found {
                    Some(found) if self.access.settled(&found) => self.settle(found),
                    _ => self.wind_up(End::Trust, cx),
                }
            }
            return;
        }
        if found.is_none() && self.assembly.is_some() && self.ending.is_none() {
            self.wind_up(End::Trust, cx);
            return;
        }
        let Some(found) = found.filter(|f| *f != self.access && self.ending.is_none()) else {
            return;
        };
        if self.access.settled(&found) {
            return self.settle(found);
        }
        let was = &self.access;
        if let Some(assembly) = &mut self.assembly
            && was.assembly_change(&found, &assembly.paths, false)
        {
            if assembly.op.is_none()
                && !assembly.interrupted
                && was.assembly_change(&found, &assembly.paths, true)
                && self.turn.is_some()
                && let Some(open) = &self.open
            {
                assembly.interrupted = true;
                self.cancelled = true;
                self.cancel_plugins();
                open.cancel();
                self.drop_replies(cx);
            }
            return;
        }
        if self.assembly.is_some() {
            self.wind_up(End::Trust, cx);
            return;
        }
        if was.repos == found.repos
            && was.trees != found.trees
            && was.trees.len() == found.trees.len()
            && was.trees.iter().zip(&found.trees).all(|(a, b)| {
                a.path == b.path
                    && blocked(
                        (self.blocks, self.spec.provider.trust),
                        &a.fingerprint,
                        &b.fingerprint,
                    )
            })
        {
            let note = Item::Note(TRUST_STALE.into());
            if self.state == State::Running && !self.items.contains(&note) {
                self.push_item(note);
                cx.notify();
            }
            return;
        }
        self.wind_up(End::Trust, cx);
    }

    fn on(&mut self, e: Event, cx: &mut Context<Self>) {
        if matches!(self.state, State::Ended(_)) {
            return;
        }
        let mode = self.option("mode").map(String::from);
        let opened = matches!(e, Event::Opened(_));
        match e {
            Event::Opened(o) => {
                self.runtime_generation = Some(backend::random());
                self.id = Some(o.id);
                (self.version, self.images) = (Some(o.version), o.images);
                self.config = o.config;
                (self.models, self.commands, self.account) = (o.models, o.commands, o.account);
                let (core, id) = (crate::core(cx).clone(), self.spec.provider.id);
                let (models, account) = (self.models.clone(), self.account.clone());
                let efforts = self.config.iter().find(|c| c.id == "effort");
                let efforts = efforts.map(|c| c.values.clone());
                let saved = blocking::run(cx, move || {
                    Preset::remember(&core, id, models, efforts, account)
                });
                crate::spawn(cx, async move |cx| {
                    if let Err(e) = saved.await {
                        cx.update(|cx| {
                            Activity::global(cx).update(cx, |a, cx| {
                                a.say(format!("Could not cache {id} capabilities: {e}"), true, cx)
                            });
                        });
                    }
                })
                .detach();
                if let Some(note) = o.note {
                    self.note(note);
                }
                if o.unread {
                    self.note(HISTORY_UNAVAILABLE.into());
                }
            }
            Event::Update(u) => self.update(u, cx),
            Event::Ask(ask, reply) => {
                let backend::Ask {
                    tool,
                    key,
                    always,
                    questions,
                    ..
                } = *ask;
                let id = backend::random();
                // A dropped reply answers `cancelled`.
                let answer = if self.cancelled {
                    Answer::Gone
                } else if !self.woken && key.as_ref().is_some_and(|k| self.rules.contains(k)) {
                    reply.send(backend::Answer::Allow);
                    Answer::Always
                } else {
                    self.replies.insert(id.clone(), (reply, key));
                    self.index_ask(&id, &tool, !questions.is_empty(), cx);
                    Answer::Waiting
                };
                self.push_item(Item::Ask {
                    id,
                    tool,
                    answer,
                    always,
                    questions,
                });
            }
            Event::Ended(r, config) => self.turn_ended(r, config, cx),
            Event::Closed => self.close(End::Closed, cx),
            Event::Exited(x) => {
                let said = crashed(&x);
                self.fail(said.clone());
                if self.assembly.is_none() {
                    self.restart_later(self.state == State::Running, cx);
                }
                self.close(End::Crashed(said), cx);
            }
        }
        // The agent drops a mode by itself, as `auto` on a model without it.
        let want = match self.woken {
            true => self.wake_mode().as_str().to_string(),
            false => self.spec.mode.clone(),
        };
        let now = self.option("mode");
        if let Some(now) = now.filter(|m| Some(*m) != mode.as_deref() && *m != want) {
            let asked = Mode::parse(&self.spec.mode).map_or(&*self.spec.mode, |m| m.label());
            let actual = Mode::parse(now).map_or(now, |m| m.label());
            let note = format!("Asked for {asked}, the session runs in {actual}.");
            if matches!(self.worker, Some(Worker::Step(_))) && self.state == State::Running {
                self.wind_up(End::Failed(note), cx);
            } else {
                self.note(note);
            }
        }
        // After the check: what `ready` applies has not reached the config yet.
        if opened && self.open.is_some() {
            self.ready(cx);
        }
        self.arm_hibernation(cx);
        cx.notify();
    }

    pub(crate) fn update(&mut self, u: Update, cx: &mut Context<Self>) {
        let mode_update = matches!(u, Update::Config(_) | Update::Mode(_));
        match u {
            Update::User(_)
            | Update::Attached(_)
            | Update::Text(_)
            | Update::Thought(_)
            | Update::Break
            | Update::PastTurn(_)
            | Update::Tool(_) => {
                let change = record(&mut self.items, &mut self.whole, &mut self.tools, u);
                self.note_change(change);
            }
            Update::Usage {
                used,
                size,
                cost,
                parts,
            } => {
                (self.usage, self.parts) = (Some((used, size)), parts);
                if let Some(c) = cost.filter(|c| c.is_finite() && *c >= 0.) {
                    if let Some(turn) = &mut self.turn
                        && turn.reported.is_none()
                    {
                        let delta = self.cost.map_or(c, |prev| (c - prev).max(0.));
                        if delta.is_finite() {
                            turn.cost = Some(turn.cost.unwrap_or(0.) + delta);
                        }
                    }
                    self.cost = Some(c);
                }
            }
            Update::ActualModel(model) => {
                if let Some(turn) = &mut self.turn {
                    turn.metrics.model = Some(model);
                }
            }
            Update::TurnUsage {
                tokens,
                cache_read,
                cache_write,
                cost,
            } => {
                if let Some(turn) = &mut self.turn {
                    turn.metrics.tokens = tokens;
                    turn.metrics.cache_read = cache_read.or(turn.metrics.cache_read);
                    turn.metrics.cache_write = cache_write.or(turn.metrics.cache_write);
                    turn.cost = cost.or(turn.cost);
                    turn.reported = Some((cx.background_executor().now(), council_record::now()));
                }
            }
            Update::TurnBegan => self.self_started(cx),
            Update::Commands(c) => self.commands = Some(c),
            Update::Tasks(t) => self.tasks = t,
            Update::Limits { windows, .. } => {
                self.limits = Some(windows);
            }
            Update::Lacks(p) => self.lacks.push(p),
            Update::Trust => _ = self.changed.unbounded_send(()),
            Update::Refused(why) => {
                self.note(format!("The agent kept its setting: {why}"));
                if self.woken && self.state == State::Running {
                    return;
                }
                if let Some(m) = self.option("mode") {
                    self.spec.mode = m.into();
                }
                self.refused = true;
            }
            Update::Note(text) => self.note(text),
            Update::Config(c) => self.config = c,
            Update::Mode(m) => {
                if let Some(c) = self.config.iter_mut().find(|c| c.id == "mode") {
                    c.value = m;
                }
            }
        }
        if mode_update
            && self.woken
            && !self.wake_pending
            && !self.cancelled
            && self.state == State::Running
            && let Some(mode) = self
                .option("mode")
                .filter(|&m| m != self.wake_mode().as_str())
        {
            self.note(format!(
                "The woken turn stopped when the agent reported mode {mode}."
            ));
            self.cancel(cx);
        }
    }

    /// A turn the agent began itself runs like one the owner prompted, minus the snapshots.
    fn self_started(&mut self, cx: &mut Context<Self>) {
        if self.state != State::Idle || self.worker.is_some() || self.is_mirror() {
            return;
        }
        (self.state, self.cancelled, self.done) = (State::Running, false, false);
        self.reset_plugin_cancel();
        (self.resume_at, self.retry_at, self.hibernation) = (None, None, None);
        self.turn = Some(ActiveTurn {
            began: cx.background_executor().now(),
            began_ms: council_record::now(),
            starts: vec![],
            metrics: Metrics::default(),
            model_choice: self.option("model").map(String::from),
            reported: None,
            cost: None,
            scope: None,
        });
    }

    fn reindex_tools(&mut self, from: usize) {
        for (i, item) in self.items.iter().enumerate().skip(from) {
            if let Item::Tool(t) = item {
                self.tools.insert(t.id.clone(), i);
            }
        }
    }

    /// The turn's end: its snapshots, what it changed and the trust re-hash, then idle again.
    fn turn_ended(
        &mut self,
        r: std::result::Result<Turn, Failure>,
        config: TurnConfig,
        cx: &mut Context<Self>,
    ) {
        self.drop_replies(cx);
        self.failure = r.as_ref().err().cloned();
        let reset = match &r {
            Err(f) if self.unattended() && limits::limited(f) => {
                let account = self.account.clone();
                Some(limits::reset_after(f, self.spec.provider.id, account, cx))
            }
            _ => None,
        };
        let tokens = r.as_ref().ok().and_then(|t| t.tokens);
        let cache_read = r.as_ref().ok().and_then(|t| t.cache_read);
        let cache_write = r.as_ref().ok().and_then(|t| t.cache_write);
        let transient = matches!(&r, Err(f) if f.cause == Some(Cause::Transient));
        let stop = match r {
            Ok(t) => Some(t.stop),
            Err(f) if f.cause == Some(Cause::OutOfExtraUsage) => {
                self.note(OUT_OF_EXTRA_USAGE.into());
                None
            }
            Err(f) => {
                self.fail(format!("The turn failed: {}", f.text));
                None
            }
        };
        let (run, starts) = match self.turn.take() {
            Some(mut turn) => {
                let starts = std::mem::take(&mut turn.starts);
                turn.metrics.tokens = tokens.or(turn.metrics.tokens);
                turn.metrics.cache_read = cache_read.or(turn.metrics.cache_read);
                turn.metrics.cache_write = cache_write.or(turn.metrics.cache_write);
                turn.metrics.model = turn.metrics.model.or_else(|| config.model.clone());
                let outcome = stop.map_or(TurnOutcome::Failed, TurnOutcome::Stopped);
                (
                    Some(self.finish_run(turn, outcome, config.effort.clone(), cx)),
                    starts,
                )
            }
            None => (None, vec![]),
        };
        if self.who.can.contains(&"done") && !self.done {
            self.note(NO_DONE.into());
        }
        if let Some((ms, record)) = run {
            self.push_item(Item::End {
                stop,
                ms,
                config,
                record,
            });
        }
        let core = crate::core(cx).clone();
        let (spec, was) = (self.spec.clone(), self.access.clone());
        let (accept, room) = (self.accept(), self.room());
        let found = blocking::run(cx, move || {
            let changes = |repo: &str, start: String| {
                let Some(end) = api::snapshot_if_present(&core, repo)? else {
                    return Ok(None);
                };
                let (from, to) = (
                    Side::Rev { rev: start.clone() },
                    Side::Rev { rev: end.clone() },
                );
                let files = api::list_changes(&core, repo, &from, &to)?;
                let paths: Vec<String> = (files.iter())
                    .flat_map(|f| {
                        [Some(&f.path), f.orig_path.as_ref()]
                            .into_iter()
                            .flatten()
                            .cloned()
                    })
                    .collect();
                let needs = Docs::read(Path::new(repo)).may_need(&paths);
                Ok::<_, Error>(Some((start, end, files, needs)))
            };
            let all: Vec<_> = (starts.into_iter())
                .map(|(r, start)| (changes(&r, start), r))
                .collect();
            let found = access(&core, &spec, accept.as_deref(), room.as_ref());
            (all, found, was, room.is_some())
        });
        self.task(cx, async move |this, cx| {
            let (all, found, was, named) = found.await;
            let reset = match reset {
                Some(reset) => reset.await,
                None => None,
            };
            this.update(cx, |s, cx| {
                let mut vanished = false;
                for (changes, repo) in all {
                    if matches!(changes, Ok(None)) {
                        vanished = true;
                        continue;
                    }
                    crate::invalidate::status_in(cx, &s.workspace, &repo).detach();
                    if s.who.can.contains(&"report_step") && repo == s.spec.repo {
                        s.step_tree = changes
                            .as_ref()
                            .ok()
                            .and_then(|c| c.as_ref().map(|(_, end, _, _)| end.clone()));
                    }
                    match changes {
                        Ok(Some((start, end, files, needs))) if !files.is_empty() => {
                            let at = s.items.iter().rposition(|i| matches!(i, Item::End { .. }));
                            let at = at.unwrap_or(s.items.len());
                            prompt_rows::splice(
                                &mut s.prompt_rows,
                                at,
                                0,
                                1 + usize::from(!needs.is_empty()),
                            );
                            if !needs.is_empty() {
                                let repo = repo.clone();
                                s.items.insert(at, Item::Docs { repo, needs });
                            }
                            let back = Back::Idle;
                            let changes = Item::Changes {
                                id: backend::random(),
                                repo,
                                start,
                                end,
                                files,
                                back,
                            };
                            s.items.insert(at, changes);
                            s.structure_rev += 1;
                            s.reindex_tools(at);
                        }
                        Err(e) => s.fail(format!(
                            "No snapshot of {} after the turn: {e}",
                            name(&repo)
                        )),
                        _ => {}
                    }
                }
                if vanished {
                    crate::invalidate::rescan(cx);
                }
                let trust_moved = match &found {
                    Ok(found) => !was.settled(found),
                    Err(_) => named,
                };
                if let (false, Ok(found)) = (trust_moved, &found) {
                    s.settle(found.clone());
                }
                if s.ending.is_none()
                    && !s.finishing
                    && !s.refused
                    && trust_moved
                    && let (Some(assembly), Ok(found)) = (s.assembly.as_ref(), found)
                    && assembly.op.is_none()
                    && (!s.cancelled || assembly.interrupted)
                    && (matches!(
                        stop,
                        Some(
                            StopReason::EndTurn
                                | StopReason::MaxTokens
                                | StopReason::MaxTurnRequests
                        )
                    ) || assembly.interrupted && stop == Some(StopReason::Cancelled))
                    && was.assembly_change(&found, &assembly.paths, true)
                {
                    s.note("Reopening the chat with the assembled checkouts.".into());
                    s.assembly_resume = Some(found);
                    s.restart_at = Some(cx.background_executor().now());
                }
                if s.assembly.take().is_some() && trust_moved && s.assembly_resume.is_none() {
                    s.return_queue();
                }
                match s.ending.take() {
                    Some(end) => s.close(end, cx),
                    None if trust_moved && !s.finishing => s.close(End::Trust, cx),
                    None if s.state == State::Running => {
                        s.state = State::Idle;
                        s.reset_plugin_cancel();
                        let id = s.id.clone();
                        let transient = transient
                            && !s.cancelled
                            && s.seat.is_none()
                            && s.spec.kind == backend::Kind::Chat;
                        if !transient {
                            s.retries = 0;
                        }
                        if transient && s.woken && take(&mut s.wake_counted) {
                            inbox::refund(cx, id.as_deref().unwrap_or_default());
                        }
                        let exhausted = transient && s.retries >= RETRY_AFTER.len();
                        if exhausted {
                            s.retries = 0;
                            s.note(format!(
                                "The provider's API failed {} times in a row, so the turn stays stopped.",
                                RETRY_AFTER.len() + 1
                            ));
                        }
                        let report = id.as_deref().is_some_and(|id| inbox::pending_report(cx, id));
                        let unread = id.as_deref().is_some_and(|id| inbox::unread(cx, id));
                        let retry_wake = stop.is_none()
                            && s.woken
                            && !s.cancelled
                            && !exhausted
                            && (report || transient && unread);
                        if retry_wake {
                            s.wake_due
                                .get_or_insert(if report { Wake::Retry } else { Wake::Message });
                        }
                        if let Some(at) = reset.filter(|_| !s.cancelled) {
                            s.wait_for_reset(at, retry_wake, cx);
                        } else if transient && !exhausted && s.queue.is_empty() && s.steering.is_none() {
                            s.retry_later(retry_wake, cx);
                        } else {
                            let keep_queue = transient
                                || stop == Some(StopReason::EndTurn)
                                || s.unattended()
                                    && matches!(
                                        stop,
                                        Some(StopReason::MaxTokens | StopReason::MaxTurnRequests)
                                    );
                            if !keep_queue {
                                s.return_queue();
                            }
                            s.next_turn(cx);
                        }
                    }
                    None => {}
                }
                s.arm_hibernation(cx);
                cx.notify();
            })
            .ok();
        });
    }

    fn next_turn(&mut self, cx: &mut Context<Self>) {
        if self.steering.is_some() {
            return;
        }
        if let Some(p) = self.queue.pop_front() {
            self.unwake();
            self.submit(p, cx);
        } else if let Some(why) = self.wake_due.take() {
            self.wake(why, cx);
        } else {
            self.unwake();
        }
    }

    fn interrupt_run(&mut self, cx: &App) {
        if let Some(turn) = self.turn.take() {
            self.finish_run(turn, TurnOutcome::Interrupted, None, cx);
        }
    }

    fn finish_run(
        &mut self,
        mut turn: ActiveTurn,
        outcome: TurnOutcome,
        effort: Option<String>,
        cx: &App,
    ) -> (u64, Option<Arc<TurnRecord>>) {
        if turn.reported.is_none() {
            turn.metrics.limit_share.clear();
        }
        let (at, finished_at_ms) = turn
            .reported
            .unwrap_or_else(|| (cx.background_executor().now(), council_record::now()));
        let ms = at.saturating_duration_since(turn.began).as_millis() as u64;
        turn.metrics.duration_ms = ms;
        self.tokens = self.tokens.saturating_add(turn.metrics.total_tokens());
        let Some(session) = self.id.clone() else {
            return (ms, None);
        };
        let kind = if self.who.council.is_some() {
            TurnKind::Council
        } else if matches!(self.worker, Some(Worker::Step(_))) {
            TurnKind::Step
        } else if matches!(self.worker, Some(Worker::Brief)) {
            TurnKind::Worker
        } else if self.spec.session_chat {
            TurnKind::Mission
        } else if self.spec.kind == backend::Kind::Draft {
            TurnKind::Draft
        } else {
            TurnKind::Chat
        };
        let record = Arc::new(TurnRecord {
            id: backend::random(),
            session,
            provider: self.spec.provider.id.into(),
            kind,
            finished_at_ms,
            metrics: turn.metrics,
            outcome,
            cost: turn.cost,
            cost_per_turn: true,
            scope: turn.scope,
            effort,
        });
        self.last_run = Some(record.clone());
        let to_save = record.clone();
        let store_repo = if self.who.council.is_some() {
            self.who
                .repo
                .as_deref()
                .or_else(|| self.who.subject.as_ref().map(|s| s.repo.as_str()))
                .unwrap_or(&self.spec.repo)
                .to_owned()
        } else {
            self.spec.repo.clone()
        };
        let core = crate::core(cx).clone();
        let saved = blocking::run(cx, move || {
            run_record::Store::open(&core, Path::new(&store_repo))?.save_turn(&to_save)
        });
        crate::spawn(cx, async move |cx| {
            if let Err(e) = saved.await {
                cx.update(|cx| {
                    Activity::global(cx).update(cx, |a, cx| {
                        a.say(format!("Could not save the turn record: {e}"), true, cx);
                    });
                });
            }
        })
        .detach();
        (ms, Some(record))
    }

    /// Lists what going back to before the turn of the `Changes` at `item` would change, or what
    /// undoing its restore would.
    pub fn restore(
        &mut self,
        id: &str,
        action: RestoreAction,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let stale =
            || Error::Other("The restore preview changed. Review the current preview.".into());
        if self.is_mirror() || self.busy() {
            return Task::ready(Err(stale()));
        }
        let Some(Item::Changes {
            repo,
            start,
            end,
            back,
            ..
        }) = self
            .items
            .iter_mut()
            .find(|i| matches!(i, Item::Changes { id: at, .. } if at == id))
        else {
            return Task::ready(Err(stale()));
        };
        let (to, end, approved) = match (&action, &*back) {
            (RestoreAction::Plan, Back::Idle | Back::Failed(_)) => {
                (start.clone(), end.clone(), None)
            }
            (RestoreAction::Plan, Back::Done { undo, after }) => {
                (undo.clone(), after.clone(), None)
            }
            (RestoreAction::Confirm(expected), Back::Planned { id, plan }) if expected == id => {
                (plan.to.clone(), plan.end.clone(), Some(plan.clone()))
            }
            (RestoreAction::Cancel(expected), Back::Planned { id, .. }) if expected == id => {
                *back = Back::Idle;
                cx.notify();
                return Task::ready(Ok(()));
            }
            _ => return Task::ready(Err(stale())),
        };
        *back = Back::Working;
        let (core, repo) = (crate::core(cx).clone(), repo.clone());
        let confirmed = approved.is_some();
        let done = blocking::run(cx, move || -> Result<Back> {
            if let Some(plan) = approved
                && let Some(after) = api::restore(&core, &repo, &plan)?
            {
                return Ok(Back::Done {
                    undo: plan.undo,
                    after,
                });
            }
            let plan = api::plan_restore(&core, &repo, &to, &end)?;
            Ok(Back::Planned {
                id: backend::random(),
                plan,
            })
        });
        let id = id.to_owned();
        cx.notify();
        crate::spawn_entity_or(
            cx,
            || Err(crate::app_closed()),
            async move |this, cx| {
                let done = done.await;
                let result = match &done {
                    Ok(Back::Planned { .. }) if confirmed => {
                        Err(Error::Other(RESTORE_STALE.into()))
                    }
                    Err(e) => Err(Error::Other(e.to_string())),
                    _ => Ok(()),
                };
                this.update(cx, |s, cx| {
                    if confirmed && matches!(done, Ok(Back::Planned { .. })) {
                        s.note(RESTORE_STALE.into());
                    }
                    if let Some(Item::Changes { back, repo, .. }) = s
                        .items
                        .iter_mut()
                        .find(|i| matches!(i, Item::Changes { id: at, .. } if at == &id))
                    {
                        *back = done.unwrap_or_else(|e| Back::Failed(e.to_string()));
                        crate::invalidate::status_in(cx, &s.workspace, repo).detach();
                    }
                    cx.notify();
                })
                .ok();
                result
            },
        )
    }

    pub(crate) fn acted(&mut self, act: Act, cx: &mut Context<Self>) {
        self.done |= matches!(act, Act::Done(_));
        self.push_item(Item::Act(act));
        cx.notify();
    }

    fn index_ask(&self, id: &str, tool: &Tool, question: bool, cx: &mut Context<Self>) {
        let title = tool
            .title
            .clone()
            .or_else(|| tool.kind.clone())
            .unwrap_or_default();
        if self.workspace.is_local() && self.who.council.is_none() {
            crate::hooks::session_waiting(
                &self.workspace.workspace,
                &self.spec.repo,
                self.id.as_deref(),
                self.who.workset.as_ref().map(|(_, id)| id.as_str()),
                id,
                &title,
                question,
                cx,
            );
        }
        waiting::ask_added(cx, id.to_owned(), &self.spec.repo, title, question);
    }

    fn drop_replies(&mut self, cx: &mut Context<Self>) {
        if let Some(op) = self.assembly.as_ref().and_then(|a| a.op.as_ref()) {
            op.cancel();
        }
        if let Some(op) = &self.gate_op {
            op.cancel();
        }
        if self.replies.is_empty() {
            return;
        }
        let ids: HashSet<String> = self.replies.drain().map(|(id, _)| id).collect();
        waiting::asks_removed(cx, ids.iter().map(String::as_str));
        for item in self.items.iter_mut().rev() {
            if let Item::Ask { id, answer, .. } = item
                && ids.contains(id)
            {
                *answer = Answer::Gone;
            }
        }
    }

    /// Adds a note to the feed.
    pub fn note(&mut self, text: String) {
        self.push_item(Item::Note(text));
    }

    pub fn fail(&mut self, text: String) {
        self.push_item(Item::Error(text));
    }

    fn task(
        &mut self,
        cx: &mut Context<Self>,
        f: impl AsyncFnOnce(WeakEntity<Self>, &mut gpui::AsyncApp) + 'static,
    ) {
        self._tasks.retain(|t| !t.is_ready());
        self._tasks.push(crate::spawn_entity(cx, f));
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Snapshot {
    pub(crate) entry_id: String,
    provider: String,
    repo: String,
    kind: backend::Kind,
    session_chat: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    session_repos: Vec<(String, String)>,
    mode: String,
    model: Option<String>,
    effort: Option<String>,
    workset: Option<(String, String)>,
    repos: Vec<RepoInfo>,
    worker: bool,
    metrics: Option<Metrics>,
    queued: Vec<(String, Vec<Chip>)>,
    prompt_states: BTreeMap<String, PromptState>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    prompt_rows: PromptRows,
    tokens: u64,
    failure: Option<Failure>,
    state: State,
    #[serde(skip_serializing_if = "Option::is_none")]
    items: Option<Transcript>,
    id: Option<String>,
    config: Vec<Config>,
    usage: Option<(u64, u64)>,
    cost: Option<f64>,
    version: Option<String>,
    models: Vec<Model>,
    commands: Option<Vec<SlashCommand>>,
    account: Option<Account>,
    tasks: Vec<backend::Task>,
    parts: Vec<ContextPart>,
    images: bool,
    limits: Option<Vec<Limit>>,
    lacks: Vec<Piece>,
    history: usize,
    last_run: Option<Arc<TurnRecord>>,
    #[serde(default)]
    resources: Option<resources::Usage>,
    #[serde(default)]
    limits_support: bool,
    #[serde(default)]
    recovering: bool,
    #[serde(default)]
    turn_began_ms: Option<i64>,
}

impl Snapshot {
    fn capture(s: &Session, items: Option<Transcript>, cx: &App) -> Self {
        Self {
            entry_id: s.entry_id.clone(),
            provider: s.spec.provider.id.into(),
            repo: s.spec.repo.clone(),
            kind: s.spec.kind,
            session_chat: s.spec.session_chat,
            session_repos: s.spec.session_repos.clone(),
            mode: s.spec.mode.clone(),
            model: s.spec.model.clone(),
            effort: s.spec.effort.clone(),
            workset: s.who.workset.clone(),
            repos: s.who.repos_in(&s.workspace, cx).to_vec(),
            worker: s.is_worker(),
            metrics: s.turn_metrics().cloned(),
            queued: s.queued(),
            prompt_states: s.prompt_states.clone(),
            prompt_rows: s.prompt_rows.clone(),
            tokens: s.tokens,
            failure: s.failure.clone(),
            state: s.state.clone(),
            items,
            id: s.id.clone(),
            config: s.config.clone(),
            usage: s.usage,
            cost: s.cost,
            version: s.version.clone(),
            models: s.models.clone(),
            commands: s.commands.clone(),
            account: s.account.clone(),
            tasks: s.tasks.clone(),
            parts: s.parts.clone(),
            images: s.images,
            limits: s.limits.clone(),
            lacks: s.lacks.clone(),
            history: s.history,
            last_run: s.last_run.clone(),
            resources: s.resources(cx),
            limits_support: s.supports_limits(),
            recovering: s.recovering(),
            turn_began_ms: s.turn_began_ms(),
        }
    }

    pub(crate) fn project(
        self,
        scope: &ScopeId,
        existing: Option<&Entity<Session>>,
        cx: &mut App,
    ) -> Result<Entity<Session>> {
        let session = existing
            .filter(|s| s.read(cx).entry_id == self.entry_id)
            .cloned()
            .unwrap_or_else(|| {
                cx.new(|_| {
                    let spec =
                        Spec::new(crate::chat::provider(&self.provider), &self.repo, self.kind);
                    let backend = backend(adapters::Config::default().backend(spec.provider));
                    let mut s =
                        Session::new(spec, None, Identity::owner(), None, scope.clone(), backend);
                    s.entry_id.clone_from(&self.entry_id);
                    s
                })
            });
        session.update(cx, |s, cx| {
            self.apply(s)?;
            cx.notify();
            Ok::<_, Error>(())
        })?;
        Ok(session)
    }

    fn apply(self, s: &mut Session) -> Result<()> {
        if let Some(items) = self.items {
            let change = items.apply(&mut s.items, &mut s.mirrored_revision)?;
            s.note_change(change);
        }
        s.spec.provider = crate::chat::provider(&self.provider);
        s.spec.repo = self.repo;
        s.spec.kind = self.kind;
        s.spec.session_chat = self.session_chat;
        s.spec.session_repos = self.session_repos;
        s.spec.mode = self.mode;
        s.spec.model = self.model;
        s.spec.effort = self.effort;
        s.who.workset = self.workset;
        s.who.repos = Some(self.repos);
        s.mirrored_worker = self.worker;
        s.mirrored_metrics = self.metrics;
        if s.mirrored_queue != self.queued {
            s.mirrored_queue = self.queued;
            s.structure_rev += 1;
        }
        s.prompt_states = self.prompt_states;
        s.prompt_rows = self.prompt_rows;
        s.tokens = self.tokens;
        s.failure = self.failure;
        s.state = self.state;
        s.id = self.id;
        s.config = self.config;
        s.usage = self.usage;
        s.cost = self.cost;
        s.version = self.version;
        s.models = self.models;
        s.commands = self.commands;
        s.account = self.account;
        s.tasks = self.tasks;
        s.parts = self.parts;
        s.images = self.images;
        s.limits = self.limits;
        s.lacks = self.lacks;
        s.history = self.history;
        s.last_run = self.last_run;
        s.mirrored_resources = self.resources;
        s.mirrored_limits_support = self.limits_support;
        s.mirrored_recovering = self.recovering;
        s.mirrored_turn_began_ms = self.turn_began_ms;
        s.who.session.clone_from(&s.id);
        Ok(())
    }
}

fn ask_mut<'a>(items: &'a mut [Item], id: &str) -> Option<&'a mut Item> {
    items
        .iter_mut()
        .rev()
        .find(|i| matches!(i, Item::Ask { id: ask_id, .. } if ask_id == id))
}

fn record(
    items: &mut Vec<Item>,
    whole: &mut usize,
    tools: &mut HashMap<String, usize>,
    update: Update,
) -> ItemChange {
    let open = items.len() > *whole;
    match (update, items.last_mut().filter(|_| open)) {
        (Update::User(t), Some(Item::User(was))) => {
            was.push_str(&t);
            ItemChange::Structural
        }
        (Update::Text(t), Some(Item::Text(was)))
        | (Update::Thought(t), Some(Item::Thought(was))) => {
            if t.is_empty() {
                return ItemChange::None;
            }
            let was_blank = was.trim_start().is_empty();
            was.push_str(&t);
            if was_blank && !was.trim_start().is_empty() {
                ItemChange::Structural
            } else {
                ItemChange::LastDelta
            }
        }
        (Update::User(t), _) => {
            items.push(Item::User(t));
            ItemChange::Structural
        }
        (Update::Attached(c), _) => {
            items.push(Item::Attached(c));
            ItemChange::Structural
        }
        (Update::Text(t), _) => {
            items.push(Item::Text(t));
            ItemChange::Structural
        }
        (Update::Thought(t), _) => {
            items.push(Item::Thought(t));
            ItemChange::Structural
        }
        (Update::Break, _) => {
            *whole = items.len();
            ItemChange::None
        }
        (Update::PastTurn(config), _) => {
            items.push(Item::PastTurn(config));
            ItemChange::Structural
        }
        (Update::Tool(t), _) => match tools.get(&t.id).and_then(|&i| items.get_mut(i)) {
            Some(Item::Tool(was)) => {
                let was_denied = was.status.as_deref() == Some("denied");
                was.update(*t);
                if was_denied != (was.status.as_deref() == Some("denied")) {
                    ItemChange::Structural
                } else {
                    ItemChange::None
                }
            }
            _ => {
                tools.insert(t.id.clone(), items.len());
                items.push(Item::Tool(*t));
                ItemChange::Structural
            }
        },
        _ => ItemChange::None,
    }
}

/// A repo's folder name.
fn name(repo: &str) -> String {
    let name = Path::new(repo).file_name();
    name.map_or(repo.into(), |n| n.to_string_lossy().into())
}

fn access(
    core: &AppState,
    spec: &Spec,
    accept: Option<&str>,
    room: Option<&Room>,
) -> Result<Access> {
    let mut access = Access::default();
    let env = core.env();
    if let Some(Room {
        owner: (ws, id),
        worker: Some(worker),
    }) = room
    {
        sessions::worker_checkout(core, ws, id, &spec.repo)?;
        if matches!(worker, Worker::Step(_)) {
            let project = trust::project(&env, Path::new(&spec.repo))?;
            if let Some(why) = project.refuses(spec.provider.trust) {
                return Err(Error::Other(format!(
                    "{} cannot run here: {why}",
                    spec.provider.name
                )));
            }
            access.trusted = true;
            access.trees.push(Tree {
                path: spec.repo.clone(),
                trusted: trust::trusted(&core.config_dir, &spec.repo, &project),
                fingerprint: project.fingerprint,
                key: project.key,
            });
            return Ok(access);
        }
    }
    if let Some(accept) = accept {
        let project = trust::project(&env, Path::new(&spec.repo))?;
        if let Some(why) = project.refuses(spec.provider.trust) {
            return Err(Error::Other(format!(
                "{} cannot run here: {why}",
                spec.provider.name
            )));
        }
        access.trusted = trust::trusted(&core.config_dir, accept, &project);
        access.trees.push(Tree {
            path: spec.repo.clone(),
            fingerprint: project.fingerprint,
            key: project.key,
            trusted: access.trusted,
        });
    }
    let add_extra = |path: &str, access: &mut Access| {
        if let Ok(project) = trust::project(&env, Path::new(path)) {
            let trusted = trust::trusted(&core.config_dir, path, &project);
            if access.trusted && project.refuses(spec.provider.trust).is_none() && trusted {
                access.dirs.push(path.to_owned());
            }
            access.trees.push(Tree {
                path: path.to_owned(),
                fingerprint: project.fingerprint,
                key: project.key,
                trusted,
            });
        }
    };
    if let Some(Room {
        owner: (ws, id),
        worker: None,
    }) = room
    {
        let repos = sessions::chat_repos(core, ws, id)?;
        let settings = core.get_settings();
        for repo in &repos {
            if knowledge::is_read_only_in(&settings, ws, Path::new(&repo.path), None) {
                continue;
            }
            add_extra(&repo.path, &mut access);
        }
        access.repos = Some(repos);
    } else if room.is_none() && !spec.session_repos.is_empty() {
        let base = Path::new(&spec.repo);
        for (_, path) in &spec.session_repos {
            if !Path::new(path).starts_with(base) {
                add_extra(path, &mut access);
            }
        }
    }
    Ok(access)
}

fn start(
    core: &AppState,
    backend: &'static dyn Backend,
    mut spec: Spec,
    past: Option<&str>,
    events: Events,
    accept: Option<String>,
    (room, workspace, plugin_skills): (Option<Room>, Option<String>, bool),
) -> Result<Started> {
    if spec.session_chat {
        sessions::prepare_chat(core, &spec.repo)?;
    }
    let access = access(core, &spec, accept.as_deref(), room.as_ref())?;
    if let Some(Room {
        worker: Some(Worker::Step(expected)),
        ..
    }) = &room
        && access.trees[0].key != *expected
    {
        return Err(Error::Other(
            "The stage checkout's agent settings changed.".into(),
        ));
    }
    spec.trusted = access.trusted;
    spec.extra_dirs.clone_from(&access.dirs);
    let ws = room
        .as_ref()
        .map(|r| r.owner.0.clone())
        .or_else(|| sessions::chat_owner(core, &spec.repo).map(|(ws, _)| ws.to_string()))
        .or(workspace)
        .or_else(|| knowledge::workspace_of(core, Path::new(&spec.repo)));
    if spec.kind == backend::Kind::Chat {
        knowledge::require_writable(core, Path::new(&spec.repo))?;
        if let Some(ws) = ws.as_deref() {
            spec.knowledge = knowledge::repos(core, ws)
                .into_iter()
                .filter(|r| r.path != spec.repo)
                .map(|r| backend::KnowledgeRoot {
                    name: r.name,
                    path: r.path,
                })
                .collect();
        }
    }
    let repo = (!spec.session_chat && Path::new(&spec.repo).join(".git").exists())
        .then_some(spec.repo.as_str());
    spec.skills = Skills::load_in(core, ws.as_deref(), repo).map_or_else(
        |_| vec![],
        |s| {
            if plugin_skills {
                s.all
            } else {
                s.without_plugins()
            }
        },
    );
    let session = match past {
        Some(id) => backend.resume(core, &spec, id, events)?,
        None => backend.open(core, &spec, events)?,
    };
    Ok(Started {
        backend,
        session,
        access,
        watch: vec![],
    })
}

/// Whether every trust file that differs between two fingerprints is one the backend never reloads
/// mid-turn (`blocks`) or one the provider does not load at all (`trust`).
fn blocked((blocks, loads): (&[&str], &[&str]), was: &str, now: &str) -> bool {
    let (was, now): (HashSet<&str>, HashSet<&str>) = (was.lines().collect(), now.lines().collect());
    let file = |l: &str| l.split_once(' ').map_or(l, |(_, f)| f).to_string();
    let mut moved = was.symmetric_difference(&now).map(|l| file(l));
    let names = |globs: &[&str], f: &str| globs.iter().any(|g| trust::names(g, Path::new(f)));
    moved.all(|f| names(blocks, &f) || !names(loads, &f))
}

/// The past sessions in the spec's folder, newest first, each archived as the host's index says.
pub fn past(spec: Spec, cx: &App) -> Task<Result<Vec<backend::Past>>> {
    let core = crate::core(cx).clone();
    blocking::run(cx, move || listed(&core, &spec))
}

pub(crate) fn listed(core: &AppState, spec: &Spec) -> Result<Vec<backend::Past>> {
    chat_index::retry_pending(core);
    let mut all = backend_for(core, spec.provider).past(core, spec)?;
    for p in &mut all {
        p.cwd = Some(spec.repo.clone());
    }
    apply_index(core, spec.provider, &mut all);
    Ok(all)
}

fn apply_index(core: &AppState, provider: &Provider, all: &mut Vec<backend::Past>) {
    let index = chat_index::index(core);
    all.retain_mut(|p| {
        p.provider = provider.id.into();
        if let Some(e) = index.get(&p.id) {
            p.owned = e.owner.as_deref() == Some(provider.id);
            if p.owned
                && let Some(cwd) = e
                    .cwd
                    .as_ref()
                    .filter(|p| sessions::chat_owner(core, p).is_some())
            {
                p.cwd = Some(cwd.clone());
            }
            p.tag = e.archived.then(|| "archived".into());
            if let Some(title) = &e.title {
                p.title.clone_from(title);
            }
            return !e.deleted_by.iter().any(|id| id == provider.id);
        }
        true
    });
}

pub const fn history_policy<T>() -> Policy<T> {
    Policy {
        fresh_for: Some(Duration::from_secs(60)),
        poll: None,
    }
}

pub fn scoped_past(
    scope: crate::calls::Scope,
    query: crate::calls::ChatQuery,
    key: String,
    cx: &mut App,
) -> Entity<Resource<Vec<backend::Past>>> {
    resource::named_for_view(
        cx,
        scope,
        key,
        history_policy(),
        vec![resource::On::ChatHistory],
        move |scope, cx| scope.chat_history(cx, query.clone()),
    )
}

pub fn past_of(
    provider: &'static Provider,
    folder: &str,
    cx: &mut App,
) -> Entity<Resource<Vec<backend::Past>>> {
    let folder = folder.to_string();
    resource::get_for_view(cx, format!("past:{}:{folder}", provider.id), || {
        Resource::new(history_policy(), move |cx| {
            let core = crate::core(cx).clone();
            let spec = Spec::new(provider, &folder, backend::Kind::Chat);
            move || listed(&core, &spec)
        })
    })
}

pub(crate) fn chat_folders(core: &AppState, workspace: &str, session: Option<&str>) -> Vec<String> {
    let mut folders: Vec<_> = chat_index::index(core)
        .into_values()
        .filter(|e| e.owner.is_some())
        .filter_map(|e| e.cwd)
        .filter(|p| {
            sessions::chat_owner(core, p)
                .is_some_and(|(ws, id)| ws == workspace && session.is_none_or(|s| s == id))
        })
        .collect();
    folders.sort();
    folders.dedup();
    folders
}

pub fn past_in_workset(
    provider: &'static Provider,
    workspace: &str,
    session: &str,
    cx: &mut App,
) -> Entity<Resource<Vec<backend::Past>>> {
    let (workspace, session) = (workspace.to_string(), session.to_string());
    resource::get_for_view(
        cx,
        format!("past:{}:{workspace}:{session}", provider.id),
        || {
            Resource::new(history_policy(), move |cx| {
                let core = crate::core(cx).clone();
                let (workspace, session) = (workspace.clone(), session.clone());
                move || {
                    let folders = chat_folders(&core, &workspace, Some(&session));
                    let history = history(&core, provider, &folders);
                    Ok(history.chats)
                }
            })
            .on(resource::On::ChatHistory)
        },
    )
}

pub fn archive_past(
    provider: &'static Provider,
    workspace: String,
    folders: Vec<String>,
    cx: &mut App,
) -> Entity<Resource<backend::History>> {
    resource::get_for_view(
        cx,
        format!("archive:{}:{workspace}:{folders:?}", provider.id),
        || {
            Resource::new(history_policy(), move |cx| {
                let core = crate::core(cx).clone();
                let (workspace, mut folders) = (workspace.clone(), folders.clone());
                move || {
                    folders.extend(chat_folders(&core, &workspace, None));
                    folders.sort();
                    folders.dedup();
                    let mut history = history(&core, provider, &folders);
                    history.chats.retain(|p| !p.owned || p.archived());
                    Ok(history)
                }
            })
            .on(resource::On::ChatHistory)
        },
    )
}

pub(crate) fn history(
    core: &AppState,
    provider: &'static Provider,
    folders: &[String],
) -> backend::History {
    let mut history = backend_for(core, provider).archive_past(core, provider, folders);
    apply_index(core, provider, &mut history.chats);
    history
}

pub(crate) fn read_transcript(
    core: &AppState,
    provider: &'static Provider,
    repo: &str,
    id: &str,
) -> Result<Vec<Update>> {
    let spec = Spec::new(provider, repo, backend::Kind::Chat);
    backend_for(core, provider).transcript(core, &spec, id)
}

pub fn transcript<T: Send + 'static>(
    provider: &'static Provider,
    repo: String,
    id: String,
    map: impl FnOnce(Vec<Update>) -> T + Send + 'static,
    cx: &App,
) -> Task<Result<T>> {
    let core = crate::core(cx).clone();
    blocking::run(cx, move || {
        read_transcript(&core, provider, &repo, &id).map(map)
    })
}

pub fn owned(provider: &'static Provider, id: String, cx: &App) -> Task<bool> {
    let core = crate::core(cx).clone();
    blocking::run(cx, move || chat_index::owned(&core, &id, provider.id))
}

/// Archives or unarchives the past session `id` in the host's index.
pub fn archive(id: String, archived: bool, cx: &App) -> Task<Result<()>> {
    let core = crate::core(cx).clone();
    let save = blocking::run(cx, move || chat_index::archive(&core, &id, archived));
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            save.await?;
            cx.update(history_changed);
            Ok(())
        },
    )
}

/// Titles conversation `id`, for its owner or its agent.
pub fn retitle(id: String, title: String, cx: &App) -> Task<Result<String>> {
    let core = crate::core(cx).clone();
    let save = blocking::run(cx, move || chat_index::retitle(&core, &id, &title));
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let title = save.await?;
            cx.update(history_changed);
            Ok(title)
        },
    )
}

pub(crate) async fn wait_closed(ids: &[String], cx: &mut gpui::AsyncApp) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let deadline = cx.background_executor().now() + Duration::from_secs(10);
    while cx.update(|cx| {
        let sessions = cx.global::<Sessions>();
        ids.iter()
            .any(|id| sessions.loading.contains(id) || sessions.open.contains(id))
    }) {
        if cx.background_executor().now() >= deadline {
            return Err(Error::Other("The agent is still closing this chat.".into()));
        }
        cx.background_executor().timer(FRAME).await;
    }
    Ok(())
}

/// Deletes an owned conversation and records its provider’s deletion.
pub fn delete(spec: Spec, id: String, cx: &App) -> Task<Result<()>> {
    let core = crate::core(cx).clone();
    let provider = spec.provider.id;
    let scratch = sessions::chat_owner(&core, &spec.repo).is_some();
    let gone = id.clone();
    let delete = move || {
        if !chat_index::owned(&core, &id, spec.provider.id) {
            return Err(Error::Other(
                "Only chats created by Detached can be deleted.".into(),
            ));
        }
        let index = chat_index::index(&core);
        let indexed_cwd = index.get(&id).and_then(|e| e.cwd.as_deref());
        let scratch = scratch
            && indexed_cwd == Some(spec.repo.as_str())
            && !index.iter().any(|(other, e)| {
                other != &id && e.owner.is_some() && e.cwd.as_deref() == Some(spec.repo.as_str())
            });
        backend_for(&core, spec.provider).delete(&core, &spec, &id)?;
        chat_index::deleted(&core, &id, provider)?;
        let mut repos = vec![Path::new(&spec.repo)];
        if let Some(cwd) = indexed_cwd {
            repos.push(Path::new(cwd));
        }
        let _ = run_record::delete_chat_turns(&core, &id, &repos);
        if scratch {
            sessions::remove_chat_dir(&core, &spec.repo)?;
        }
        Ok(())
    };
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            cx.update(|cx| {
                let live: Vec<_> = all(cx)
                    .filter(|s| s.read(cx).id.as_deref() == Some(gone.as_str()))
                    .collect();
                for s in live {
                    s.update(cx, |s, cx| s.end(cx));
                }
            });
            wait_closed(std::slice::from_ref(&gone), cx).await?;
            let delete = cx.update(|cx| {
                if cx.global::<Sessions>().terminal.contains_key(&gone) {
                    return Err(Error::Other(
                        "Close the terminal before deleting this chat.".into(),
                    ));
                }
                Ok(blocking::run(cx, delete))
            })?;
            delete.await?;
            cx.update(|cx| {
                history_changed(cx);
                inbox::forget(cx, gone)
            })
            .await
        },
    )
}

pub(crate) fn backend_for(core: &AppState, provider: &Provider) -> &'static dyn Backend {
    let config: adapters::Config = core
        .get_settings()
        .block(adapters::BLOCK)
        .unwrap_or_default();
    backend(config.backend(provider))
}

fn configured(provider: &Provider, cx: &App) -> &'static dyn Backend {
    let config: adapters::Config = Settings::get(cx).block(adapters::BLOCK).unwrap_or_default();
    backend(config.backend(provider))
}

fn backend(name: backend::Name) -> &'static dyn Backend {
    match name {
        backend::Name::Acp => detached_acp::backend(),
        backend::Name::Direct => backend::direct(),
        backend::Name::Codex => backend::codex(),
    }
}

pub mod probe;

#[cfg(test)]
pub(crate) mod tests;
