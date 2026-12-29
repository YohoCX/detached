//! Agent sessions on their provider's backend, headless: start or resume, prompt, stream, cancel
//! and end, with each turn's snapshots and trust checks and the host's answers to permissions. A
//! view draws `items`.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use detached_core::asks::Danger;
use detached_core::backend::{
    self, Account, Backend, Chip, Config, ContextPart, Failure, Limit, Mode, Model, Piece,
    Question, Setting, SlashCommand, Spec, StopReason, Tool, TurnConfig, Update,
};
use detached_core::docs::Need;
use detached_core::error::Result;
use detached_core::git::snapshot::Restore;
use detached_core::host::Act;
use detached_core::plugins::PluginFilter;
use detached_core::run_record::{self, Metrics, TurnRecord};
use detached_core::said::Rule;
use detached_core::state::Cancel;
use detached_core::trust;
use detached_core::types::FileChange;
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use gpui::{App, Context, Entity, EntityId, Global, Task, WeakEntity};
use serde::{Deserialize, Serialize};

use crate::blocking::{self, FRAME};
use crate::calls::ScopeId;
use crate::host::Identity;
use crate::inbox::Wake;
use crate::resource;

mod access;
use access::{Access, AssemblyChange, OpenOpts, Worker};
mod asks;
mod backends;
pub(crate) use backends::backend_for;
use backends::{backend, backend_name_for, configured_name};
mod chat_history;
pub use chat_history::{
    archive, delete, forget_missions_of, history_policy, messages, missions_of, owned, past,
    past_of, retitle, scoped_past, transcript,
};
pub(crate) use chat_history::{history, listed, read_whole_transcript, search_words, wait_closed};
mod events;
mod fresh;
mod guard;
use events::{record, wake};
pub mod limits;
mod open;
mod own;
pub(crate) mod plan;
pub use plan::task_title;
pub mod probe;
mod prompt_rows;
use prompt_rows::PromptRows;
mod queue;
use queue::Steering;
pub use queue::{QueueEdit, Queued, Submission};
mod recovery;
pub(crate) use recovery::{Retry, wake_target};
mod renew;
pub mod resources;
mod snapshot;
mod story;
pub(crate) use snapshot::Snapshot;
mod summary;
pub(crate) use summary::Told;
pub use summary::{Summary, observe_summary};
mod tool_time;
mod tools;
#[cfg(test)]
use tools::host_tools;
mod transcript;
use transcript::ItemChange;
pub use transcript::Rows;
pub(crate) use transcript::{ChatDeltas, Transcript, Transcripts};
pub(crate) use work::room;
mod turns;
mod wakes;
pub mod work;
mod worker_asks;

/// The mode that `set` takes back after a model without it.
pub const AUTO: &str = Mode::Auto.as_str();

pub const HISTORY_UNAVAILABLE: &str = "History unavailable: the session goes on without it.";

/// The prompt of a turn the host starts by itself after a crash or a limit's reset.
pub const CONTINUE: &str = "Continue where you left off.";

const CONTINUE_ASSEMBLY: &str = "The approved session assembly succeeded. Continue the task using \
the session's current checkouts. Check what already completed before taking further actions. \
Do not repeat the assembly or actions already performed.";

pub const NO_DONE: &str = "It ended its turn without a report.";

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
        /// It undoes a restore.
        #[serde(default)]
        undoes: bool,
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
        always: Option<Rule>,
        questions: Vec<Question>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        danger: Option<Box<Danger>>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        by_lead: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        answers: BTreeMap<String, String>,
    },
    /// What a turn changed in one repo's worktree, between two snapshots.
    Changes {
        id: String,
        repo: String,
        start: String,
        end: String,
        files: Vec<FileChange>,
        #[serde(default)]
        lines: Option<(usize, usize)>,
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

struct PreparedTurn {
    trees: Vec<(Result<String>, String)>,
    /// What the lead of a mission has not heard of its list.
    news: String,
}

pub struct Session {
    entry_id: String,
    runtime_generation: Option<String>,
    mirrored_revision: u64,
    mirrored_queue: Vec<(String, Vec<Chip>)>,
    /// None from a machine that gives no keys.
    mirrored_keys: Option<Vec<(u64, Option<String>)>>,
    mirrored_worker: bool,
    mirrored_turn_began_ms: Option<i64>,
    mirrored_metrics: Option<Metrics>,
    mirrored_resources: Option<resources::Usage>,
    mirrored_caps: snapshot::MirroredCaps,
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
    pub items: Rows,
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
    /// The last removed ones first.
    pub(crate) removed: VecDeque<Submission>,
    steering: Option<Steering>,
    /// The message of this turn, while the agent has shown no sign that it has it.
    given: Option<Submission>,
    prompt_states: BTreeMap<String, PromptState>,
    /// The last transcript item of each remote prompt carries its delivery status.
    prompt_rows: PromptRows,
    /// A prompt to send in the next session, with `queue` behind it.
    pub unsent: Option<Submission>,
    /// What the agent has not heard, for its chat to give back to the box.
    pub(crate) returned: Vec<Submission>,
    /// Receipts of what the agent has heard, for its chat to keep.
    pub(crate) heard: Vec<String>,
    /// What was said in the rows that `discard_replayed` took.
    replayed: Vec<Item>,
    /// Out of the queue while a person changes it.
    pub editing: Option<Submission>,
    /// Stopped by its owner: what has not gone out goes to `returned`, not to the next session.
    gives_back: bool,
    /// The agent refused a switch since this was last taken: what it kept is in `config`.
    pub refused: bool,
    /// Settings picked while the session starts or woken turns run, applied once it has or they
    /// ended.
    picked: Vec<Setting>,
    /// Waiting asks by id, with their keys; dropped before `open`, so their answers go out first.
    replies: HashMap<String, (backend::Reply, Option<String>)>,
    /// The asks of its workers that waited for the owner when this lead last heard of them.
    told_waits: HashSet<String>,
    assembly: Option<AssemblyChange>,
    assembly_resume: Option<Access>,
    gate_op: Option<blocking::QueryId>,
    /// Dropped, it closes on its backend.
    open: Option<Box<dyn backend::Session>>,
    access: Access,
    /// The trust paths its backend keeps from loading mid-turn.
    blocks: &'static [&'static str],
    backend_name: backend::Name,
    backend: &'static dyn Backend,
    /// "Always allow" answers, kept by the host: the asks' keys.
    rules: Vec<String>,
    turn: Option<ActiveTurn>,
    last_snapshots: Vec<(String, String)>,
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
    tool_times: tool_time::ToolTimes,
    /// The running turn reported `done`.
    done: bool,
    /// Woken turns run, one after another: the owner's mode comes back after the last.
    woken: bool,
    wake_pending: bool,
    /// New messages came while it was busy: it is woken once idle.
    pub(crate) wake_due: Option<Wake>,
    trust_wake: bool,
    renewal: renew::Renewal,
    /// Restarts after a crash, in ms since the epoch, carried to the session that goes on.
    restarts: Vec<u64>,
    /// When the crashed agent restarts in a new session.
    restart_at: Option<Instant>,
    /// Wall-clock deadline of a crash restart, in ms since the epoch.
    restart_at_ms: Option<u64>,
    /// A crash cut its turn: the session that goes on continues it.
    resume: bool,
    /// When the limit that failed its turn resets, in ms since the epoch: the turn goes on then.
    pub(crate) resume_at: Option<u64>,
    /// What goes on then is a wake.
    pub(crate) resume_wakes: bool,
    /// When the limit that failed its turn resets, also for a chat that does not go on by itself.
    pub(crate) out_until: Option<u64>,
    /// The next try of a turn that failed on a passing API error, and how many there were in a row.
    pub(crate) retry_at: Option<Retry>,
    pub(crate) retries: usize,
    /// The woken turn running counted against its group's cap.
    wake_counted: bool,
    /// Asks for a trust recheck, from the watcher or the agent's own report.
    changed: mpsc::UnboundedSender<()>,
    /// Taken by the recheck loop once the session started.
    changes: Option<mpsc::UnboundedReceiver<()>>,
    _watch: Option<trust::Watch>,
    _held: Option<gpui::Subscription>,
    _tasks: Vec<Task<()>>,
    /// Looks whether the model picked last is free of the limit.
    _model_check: Option<Task<()>>,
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
    open: HashMap<String, EntityId>,
    /// Ids whose resume has not returned: one ended meanwhile closes only then.
    loading: HashSet<String>,
    /// Resumes of an id still loading or open, which start once that is over.
    waiting: Vec<WeakEntity<Session>>,
    terminal: HashMap<String, Option<oneshot::Sender<()>>>,
    all: Vec<WeakEntity<Session>>,
    plans: plan::Plans,
}

impl Global for Sessions {}

pub(crate) fn init(cx: &mut App) {
    resources::init(cx);
    let (tx, mut rx) = mpsc::unbounded::<Job>();
    cx.set_global(Sessions {
        tx,
        open: HashMap::new(),
        loading: HashSet::new(),
        waiting: vec![],
        terminal: HashMap::new(),
        all: vec![],
        plans: plan::Plans::default(),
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

impl Session {
    pub fn plugin_filter(&self) -> PluginFilter {
        self.plugin_filter.read().unwrap().clone()
    }

    pub fn set_plugin_filter(&mut self, filter: PluginFilter) {
        *self.plugin_filter.write().unwrap() = filter;
    }

    pub(crate) fn worker_plugins(&self, requested: Option<&[String]>) -> PluginFilter {
        self.plugin_filter().narrowed(requested)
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
        match &self.mirrored_keys {
            Some(keys) if self.is_mirror() => keys.len() < self.mirrored_queue.len(),
            _ => self.steering.is_some(),
        }
    }

    pub(crate) fn pending_prompts(&self) -> impl Iterator<Item = &Submission> {
        self.steering
            .iter()
            .map(|pending| &pending.submission)
            .chain(&self.queue)
    }

    /// What to keep over a restart of the app.
    pub(crate) fn unheard(&self) -> impl Iterator<Item = &Submission> {
        let waits = self.pending_prompts().chain(&self.editing);
        self.given.iter().chain(waits)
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
        let (notes, talk): (Vec<_>, Vec<_>) = (self.items.drain(..history))
            .partition(|i| matches!(i, Item::Note(_) | Item::Error(_)));
        self.replayed
            .extend(talk.into_iter().filter(Item::is_user_turn));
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

    pub(super) fn caps(&self) -> snapshot::MirroredCaps {
        if self.is_mirror() {
            self.mirrored_caps
        } else {
            self.backend.caps_for(self.spec.provider).into()
        }
    }

    pub fn supports_limits(&self) -> bool {
        self.caps().limits
    }

    pub(super) fn set_backend(&mut self, name: backend::Name) {
        self.backend_name = name;
        self.backend = backend(name);
        self.blocks = self.backend.caps().blocks;
    }

    /// A turn runs, waits for the session to start, or comes after a crash's restart.
    pub fn busy(&self) -> bool {
        self.state == State::Running
            || self.steering.is_some()
            || !self.holds_queue() && !(self.queue.is_empty() && self.mirrored_queue.is_empty())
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
    /// a crash or a limit.
    fn unattended(&self) -> bool {
        self.sees_to_limits()
            && matches!(
                self.spec.provider.parse_mode(&self.spec.mode),
                Some(Mode::Auto | Mode::Full)
            )
    }

    /// A Council and a task list see to the limits of their agents.
    fn sees_to_limits(&self) -> bool {
        self.seat.is_none()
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

    fn step_active(&self) -> bool {
        self.ending.is_none() && !self.cancelled && self.turn.is_some()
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

#[cfg(test)]
pub(crate) mod tests;
