use std::future::{Future, pending};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::types::{
    FileMatch, FindQuery, LogQuery, LogRow, PullResult, RepoStatus, WorkingLineCounts,
};
use detached_core::{api, state::AppState};
use futures::channel::{mpsc, oneshot};
use futures::future::{AbortHandle, AbortRegistration, Abortable, Either, LocalBoxFuture, select};
use futures::{FutureExt, SinkExt, Stream, StreamExt, pin_mut, stream};
use gpui::{App, AsyncApp, Task};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::activity::Activity;
use crate::blocking::{self, QueryId};
use crate::doc::{DiffDoc, Location};
use crate::proc;
use crate::pty::{self, Ptys};
use crate::remote::devices;
use crate::remote::{self, Connection, Gate, Ticket, Version, within};
use crate::secrets::EnvEdit;
use crate::sharing::{Sharing, SharingEdit};
use crate::update::{self, HostAction, HostStatus};
use crate::workspace::Workspace;

mod chat;
mod council;
mod files;
mod forge;
mod git;
mod history;
mod jira;
pub(crate) mod pages;
mod repos;
mod review;
mod settings;
mod worksets;

pub use chat::{
    ArchiveHistory, AskAnswer, Attachment, ChatAction, ChatQuery, ChatRef, HistoryEdit, IMAGE_MAX,
    OpenChat,
};
pub use council::{CouncilAction, CouncilRef};
pub use detached_core::git::diff::TextWrite;
pub use detached_core::types::Folders;
pub use files::{FileData, FileRead, FileSettingsEdit, FileSource, OpenedFile, PreviewDocs};
pub use forge::{
    ForgeEdit, ForgeRead, ForgeView, MrComparison, MrDetail, PipelineHosts, PipelineRunOptions,
};
pub use git::{SyncOp, WorktreeEdit, WorktreeRecipe};
pub use history::{CommitComparison, CommitView, EMPTY_TREE, FindMatch};
pub use jira::{JiraBoards, JiraEdit, JiraIssueDetail, JiraRead, JiraView};
pub use repos::{BranchEdit, BranchResult, WorkspaceEdit};
pub use review::{FindingRef, FixAction};
pub use settings::{SettingsEdit, SettingsPage};
use worksets::WorksetReply;
pub use worksets::{
    EditSession, InspectWorktrees, ProvisionPreview, RunWorkset, WorksetQuery, WorksetRun,
};

const BUFFER: usize = 4;
const BATCH_ITEMS: usize = 512;
pub const MAX_FRAME: usize = 32 * 1024 * 1024;
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
const ACK_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Call {
    Status {
        repo: String,
    },
    WorkingLineCounts {
        repo: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<String>,
    },
    Log {
        repo: String,
        query: LogQuery,
    },
    CommitDetails {
        repo: String,
        shas: Vec<String>,
        comparison: CommitComparison,
    },
    CommitSubjects {
        repo: String,
        shas: Vec<String>,
    },
    BranchesContaining {
        repo: String,
        sha: String,
    },
    CommitUrl {
        repo: String,
        sha: String,
    },
    Find {
        repos: Vec<String>,
        rev: Option<String>,
        query: FindQuery,
    },
    QuickOpen {
        repos: Vec<String>,
        rev: Option<String>,
        query: String,
        limit: u32,
    },
    AvailableFiles(Vec<Location>),
    FileTree {
        repo: String,
        rev: Option<String>,
        dir: Option<String>,
    },
    ReadFile {
        source: FileSource,
        image: bool,
    },
    PreviewDocs(String),
    InlineImage {
        root: String,
        rev: Option<String>,
        path: String,
    },
    FilePatch(DiffDoc),
    CompareFiles {
        repo: String,
        base: String,
    },
    ResolveFiles {
        paths: Vec<PathBuf>,
        places: Vec<(String, String)>,
    },
    Forge {
        repo: String,
        read: ForgeRead,
    },
    JiraRead(JiraRead),
    JiraEdit(JiraEdit),
    SessionsForMr {
        number: u64,
    },
    ReadSettings {
        repo: Option<String>,
    },
    Skills {
        repo: Option<String>,
    },
    Plugins,
    PluginCatalog {
        fetch: bool,
    },
    PluginRows(crate::plugins::TabRef),
    PluginActionPreview {
        tab: crate::plugins::TabRef,
        action: String,
        row: Option<detached_core::plugins::Row>,
    },
    PluginSecrets {
        scope: detached_core::plugins::Scope,
        id: String,
    },
    PluginLog {
        scope: detached_core::plugins::Scope,
        id: String,
    },
    TestPluginMcp(crate::plugins::InstallRef),
    PluginGlobalActionPreview(crate::plugins::GlobalActionRef),
    CheckPluginUpdate(crate::plugins::InstallRef),
    PluginExtDocsSearch {
        query: String,
        provider: Option<String>,
        limit: usize,
    },
    PluginExtDocGet {
        provider: String,
        id: String,
    },
    EnvOverrides {
        checkout: String,
    },
    ProcessDefinitions {
        repo: String,
    },
    CheckScripts {
        repo: String,
    },
    ProcessLog {
        repo: String,
        name: String,
    },
    Ports,
    Sessions {
        workspace: String,
    },
    ReadSharing {
        repo: String,
    },
    WorkHistory,
    ReportManifest(detached_core::report::Source),
    ReportChunk {
        report: detached_core::report::Source,
        part: detached_core::report::Part,
        offset: u64,
    },
    PreviewSharing {
        repo: String,
        item: detached_core::store::Item,
    },
    VerifyAccount(String),
    Folders {
        path: Option<String>,
    },
    Branches {
        repo: String,
    },
    WorktreeRecipe {
        repo: String,
    },
    SaveFile {
        source: FileSource,
        text: String,
        base: Option<[u8; 32]>,
    },
    EditFileSettings(FileSettingsEdit),
    EditFinish(detached_core::sessions::finish::Edit),
    StopFinishAgent {
        session: String,
        entry: String,
    },
    EditSettings(SettingsEdit),
    EditSkills(crate::skills::Edit),
    EditPlugin(crate::plugins::Edit),
    SavePluginSecrets {
        scope: detached_core::plugins::Scope,
        id: String,
        vars: Vec<(String, Option<String>)>,
    },
    RunPluginAction {
        tab: crate::plugins::TabRef,
        action: String,
        row: Option<detached_core::plugins::Row>,
        preview: crate::plugins::CommandPreview,
    },
    RunPluginGlobalAction {
        target: crate::plugins::GlobalActionRef,
        title: String,
        preview: Option<crate::plugins::CommandPreview>,
    },
    OpenPluginTui(crate::plugins::TabRef),
    EditAgents(crate::agents::Edit),
    OpenAgentTerminal {
        cwd: PathBuf,
        id: String,
        install: bool,
    },
    EditEnv(EnvEdit),
    EditProcess {
        repo: String,
        edit: proc::Edit,
    },
    EditSharing(SharingEdit),
    EditWorkspace(WorkspaceEdit),
    EditBranch {
        repo: String,
        edit: BranchEdit,
    },
    Sync {
        repo: String,
        op: SyncOp,
    },
    EditWorktree {
        repo: String,
        edit: WorktreeEdit,
    },
    WorksetQuery(WorksetQuery),
    ReadLimits,
    PreviewAcceptance(String),
    AcceptSession {
        id: String,
        rows: Vec<detached_core::sessions::acceptance::Selection>,
        action: detached_core::sessions::acceptance::Action,
    },
    DraftAcceptance {
        id: String,
        draft: review::DraftEdit,
    },
    FixAction {
        finding: FindingRef,
        action: FixAction,
    },
    EditSession(EditSession),
    RunWorkset {
        tag: String,
        run: RunWorkset,
    },
    ChatQuery(ChatQuery),
    PromptReceipt {
        chat: String,
        receipt: String,
    },
    OpenChat(OpenChat),
    StopAgent(String),
    ChatAction {
        chat: String,
        action: ChatAction,
    },
    AnswerAsk {
        entry: String,
        id: String,
        answer: AskAnswer,
    },
    EditChatHistory(HistoryEdit),
    RetitleChat {
        id: String,
        title: String,
    },
    CouncilHistory {
        repo: String,
        read_only: bool,
    },
    PreviewCouncil(detached_core::council::run::Start),
    StartCouncil(detached_core::council::run::Start),
    AcceptCouncil(Box<detached_core::council::run::Preview>),
    MarkCouncilBranch(detached_core::council::marks::Branch),
    CouncilAction {
        run: CouncilRef,
        action: CouncilAction,
    },
    CreateMr {
        repo: String,
        input: detached_core::types::CreateMr,
        source: Box<detached_core::types::NewMr>,
    },
    EditForge {
        repo: String,
        edit: ForgeEdit,
    },
    FetchMr {
        repo: String,
        project: detached_core::types::Project,
        number: u64,
    },
    CancelOp {
        op: u64,
    },
    OpenPty {
        cwd: PathBuf,
    },
    ClosePty {
        pty: pty::Id,
    },
    HostUpdateStatus,
    HostUpdate {
        action: HostAction,
    },
    RemoteInfo,
    CheckNetwork,
    EnrollRelay {
        url: String,
        id: String,
        code: String,
    },
    #[cfg(test)]
    TestWrite,
}

#[derive(Debug)]
pub enum WriteOutcome<T> {
    Confirmed(T),
    Refused(Error),
    Unknown,
}

impl Call {
    fn is_write(&self) -> bool {
        match self {
            Self::Status { .. }
            | Self::WorkingLineCounts { .. }
            | Self::Log { .. }
            | Self::CommitDetails { .. }
            | Self::CommitSubjects { .. }
            | Self::BranchesContaining { .. }
            | Self::CommitUrl { .. }
            | Self::Find { .. }
            | Self::QuickOpen { .. }
            | Self::AvailableFiles(_)
            | Self::FileTree { .. }
            | Self::ReadFile { .. }
            | Self::PreviewDocs(_)
            | Self::InlineImage { .. }
            | Self::FilePatch(_)
            | Self::CompareFiles { .. }
            | Self::ResolveFiles { .. }
            | Self::Forge { .. }
            | Self::JiraRead(_)
            | Self::SessionsForMr { .. }
            | Self::ReadSettings { .. }
            | Self::Skills { .. }
            | Self::Plugins
            | Self::PluginCatalog { .. }
            | Self::PluginRows(_)
            | Self::PluginActionPreview { .. }
            | Self::PluginSecrets { .. }
            | Self::PluginLog { .. }
            | Self::TestPluginMcp(_)
            | Self::PluginGlobalActionPreview(_)
            | Self::CheckPluginUpdate(_)
            | Self::PluginExtDocsSearch { .. }
            | Self::PluginExtDocGet { .. }
            | Self::EnvOverrides { .. }
            | Self::ProcessDefinitions { .. }
            | Self::CheckScripts { .. }
            | Self::ProcessLog { .. }
            | Self::Ports
            | Self::Sessions { .. }
            | Self::ReadSharing { .. }
            | Self::PreviewSharing { .. }
            | Self::WorkHistory
            | Self::ReportManifest(_)
            | Self::ReportChunk { .. }
            | Self::VerifyAccount(_)
            | Self::Folders { .. }
            | Self::Branches { .. }
            | Self::WorktreeRecipe { .. }
            | Self::HostUpdateStatus
            | Self::RemoteInfo
            | Self::CheckNetwork
            | Self::ReadLimits
            | Self::PreviewAcceptance(_)
            | Self::WorksetQuery(_)
            | Self::ChatQuery(_)
            | Self::PromptReceipt { .. }
            | Self::CouncilHistory { .. } => false,
            Self::SaveFile { .. }
            | Self::EditFileSettings(_)
            | Self::EditFinish(_)
            | Self::StopFinishAgent { .. }
            | Self::EditSettings(_)
            | Self::EditSkills(_)
            | Self::EditPlugin(_)
            | Self::SavePluginSecrets { .. }
            | Self::RunPluginAction { .. }
            | Self::RunPluginGlobalAction { .. }
            | Self::OpenPluginTui(_)
            | Self::EditAgents(_)
            | Self::OpenAgentTerminal { .. }
            | Self::EditEnv(_)
            | Self::EditProcess { .. }
            | Self::EditSharing(_)
            | Self::EditWorkspace(_)
            | Self::EditBranch { .. }
            | Self::Sync { .. }
            | Self::EditWorktree { .. }
            | Self::AcceptSession { .. }
            | Self::DraftAcceptance { .. }
            | Self::FixAction { .. }
            | Self::EditSession(_)
            | Self::RunWorkset { .. }
            | Self::OpenChat(_)
            | Self::StopAgent(_)
            | Self::ChatAction { .. }
            | Self::AnswerAsk { .. }
            | Self::EditChatHistory(_)
            | Self::RetitleChat { .. }
            | Self::StartCouncil(_)
            | Self::PreviewCouncil(_)
            | Self::AcceptCouncil(_)
            | Self::MarkCouncilBranch(_)
            | Self::CouncilAction { .. }
            | Self::CreateMr { .. }
            | Self::EditForge { .. }
            | Self::JiraEdit(_)
            | Self::FetchMr { .. }
            | Self::CancelOp { .. }
            | Self::OpenPty { .. }
            | Self::ClosePty { .. }
            | Self::HostUpdate { .. }
            | Self::EnrollRelay { .. } => true,
            #[cfg(test)]
            Self::TestWrite => true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct HostedPty {
    pub id: pty::Id,
    boot: String,
}

impl HostedPty {
    pub fn local(id: pty::Id) -> Self {
        Self {
            id,
            boot: String::new(),
        }
    }
}

#[derive(Debug)]
pub enum AttachError {
    Disconnected,
    Unavailable(String),
}

pub struct PtyLink {
    pipe: Pipe,
    connection: Option<Connection>,
    input: PtyInput,
    _send: Task<()>,
    _serve: Option<Task<Result<()>>>,
    next: u64,
    ready: bool,
    restored: bool,
    reports_leader: bool,
}

#[derive(Clone)]
pub struct PtyInput {
    tx: mpsc::UnboundedSender<(Vec<u8>, pty::Charge)>,
    budget: pty::Budget,
    connection: Option<Connection>,
}

impl PtyInput {
    pub fn try_send(&mut self, control: pty::Control) -> Result<()> {
        if self
            .connection
            .as_ref()
            .is_some_and(|conn| conn.lost.clone().now_or_never().is_some())
        {
            return Err(closed());
        }
        let bytes = match &control {
            pty::Control::Input(bytes) => bytes.len().max(64),
            pty::Control::Resize(_) | pty::Control::TakeControl => 64,
        };
        let charge = self.budget.reserve(bytes, pty::INPUT_BYTES)?;
        let frame = encode(&control)?;
        self.tx
            .unbounded_send((frame, charge))
            .map_err(|_| closed())
    }
}

impl PtyLink {
    async fn attach(
        mut pipe: Pipe,
        connection: Option<Connection>,
        serve: Option<Task<Result<()>>>,
        offset: u64,
        cx: &AsyncApp,
    ) -> std::result::Result<Self, AttachError> {
        let response = within(
            cx,
            OPEN_TIMEOUT,
            pipe.recv::<std::result::Result<Option<bool>, String>>(),
        );
        let reports_leader = until_disconnect(connection.as_ref(), response)
            .await
            .and_then(std::convert::identity)
            .map_err(|_| AttachError::Disconnected)?
            .map_err(AttachError::Unavailable)?
            .unwrap_or(false);
        let (tx, mut queued) = mpsc::unbounded();
        let mut outgoing = pipe.tx.clone();
        let connected = connection.clone();
        let send = cx.spawn(async move |_| {
            _ = until_disconnect(connected.as_ref(), async move {
                while let Some((frame, _charge)) = queued.next().await {
                    if outgoing.send(frame).await.is_err() {
                        break;
                    }
                }
            })
            .await;
        });
        Ok(Self {
            pipe,
            input: PtyInput {
                tx,
                budget: pty::Budget::default(),
                connection: connection.clone(),
            },
            connection,
            _send: send,
            _serve: serve,
            next: offset,
            ready: false,
            restored: false,
            reports_leader,
        })
    }

    pub async fn send(&mut self, control: pty::Control) -> Result<()> {
        if !self.ready {
            return Err(Error::Other("Terminal replay is still in progress".into()));
        }
        until_disconnect(self.connection.as_ref(), self.pipe.send(&control)).await?
    }

    pub fn reports_leader(&self) -> bool {
        self.reports_leader
    }

    pub fn input(&self) -> Option<PtyInput> {
        self.ready.then(|| self.input.clone())
    }

    pub async fn recv(&mut self) -> Result<pty::Event> {
        let event: pty::Event =
            until_disconnect(self.connection.as_ref(), self.pipe.recv()).await??;
        match &event {
            pty::Event::Changed {
                change: pty::Change::Resize(size),
                ..
            } if !size.valid() => {
                return Err(invalid());
            }
            pty::Event::Changed { offset, .. } if *offset == self.next => self.next += 1,
            pty::Event::Snapshot { next, size, bytes }
                if !self.ready
                    && !self.restored
                    && size.valid()
                    && bytes.len() <= pty::SNAPSHOT_BYTES
                    && *next > self.next =>
            {
                self.next = *next;
                self.restored = true;
            }
            pty::Event::Ready { next } if !self.ready && *next == self.next => self.ready = true,
            pty::Event::Exited | pty::Event::InputRefused(_) | pty::Event::Leader(_)
                if self.ready => {}
            _ => return Err(invalid()),
        }
        Ok(event)
    }
}

type Open = dyn Fn() -> LocalBoxFuture<'static, Result<Pipe>>;

#[derive(Clone)]
enum Link {
    Local,
    Remote(Rc<Open>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Machine {
    #[default]
    Local,
    Host(String),
}

impl Machine {
    pub fn is_local(&self) -> bool {
        *self == Self::Local
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ScopeId {
    pub machine: Machine,
    pub workspace: String,
}

impl ScopeId {
    pub fn local(workspace: String) -> Self {
        Self {
            machine: Machine::Local,
            workspace,
        }
    }

    pub fn is_local(&self) -> bool {
        self.machine.is_local()
    }

    pub fn draft_key(&self, path: PathBuf) -> detached_core::drafts::Key {
        detached_core::drafts::Key::new(self.ui_key("file.draft", &[]), path, self.is_local())
    }

    pub fn ui_key(&self, prefix: &str, tail: &[&str]) -> String {
        match &self.machine {
            Machine::Local => [prefix, &self.workspace]
                .into_iter()
                .chain(tail.iter().copied())
                .collect::<Vec<_>>()
                .join("."),
            Machine::Host(host) => {
                format!(
                    "remote.{prefix}.{}",
                    serde_json::json!([host, self.workspace, tail])
                )
            }
        }
    }
}

#[derive(Clone)]
pub struct Scope {
    id: ScopeId,
    link: Link,
    gate: Option<Gate>,
}

#[derive(Clone)]
pub struct HostUpdateTarget {
    scope: Scope,
    boot: Option<String>,
}

impl HostUpdateTarget {
    pub fn confirm(&self, cx: &mut App, action: HostAction) -> Task<WriteOutcome<()>> {
        if self.scope.id.is_local() {
            let task = update::host_action(self.scope.id.clone(), action, cx);
            return crate::spawn_or(
                cx,
                || WriteOutcome::Unknown,
                async move |_| match task.await {
                    Ok(()) => WriteOutcome::Confirmed(()),
                    Err(error) => WriteOutcome::Refused(error),
                },
            );
        }
        if self
            .scope
            .stamp()
            .flatten()
            .is_some_and(|ticket| self.boot.as_deref() != Some(ticket.boot.as_str()))
        {
            return Task::ready(WriteOutcome::Refused(Error::Other(
                "The host restarted. Check for updates again".into(),
            )));
        }
        self.scope.write_call(
            cx,
            self.boot.as_deref(),
            Call::HostUpdate { action },
            written,
        )
    }
}

impl Scope {
    pub fn local(workspace: String) -> Self {
        Self {
            id: ScopeId::local(workspace),
            link: Link::Local,
            gate: None,
        }
    }

    pub fn remote<F>(host: String, workspace: String, open: impl Fn() -> F + 'static) -> Self
    where
        F: Future<Output = Result<Pipe>> + 'static,
    {
        Self {
            id: ScopeId {
                machine: Machine::Host(host),
                workspace,
            },
            link: Link::Remote(Rc::new(move || open().boxed_local())),
            gate: None,
        }
    }

    pub fn loopback(machine: String, workspace: String, host: &App) -> Self {
        let (tx, mut rx) = mpsc::channel(BUFFER);
        crate::spawn(host, async move |cx| {
            while let Some(pipe) = rx.next().await {
                cx.update(|cx| serve_local(cx, pipe)).detach();
            }
        })
        .detach();
        Self::remote(machine, workspace, move || {
            let mut tx = tx.clone();
            async move {
                let (client, host) = Pipe::pair();
                tx.send(host).await.map_err(|_| closed())?;
                Ok(client)
            }
        })
    }

    pub fn id(&self) -> &ScopeId {
        &self.id
    }

    pub(crate) fn with_gate(mut self, gate: Gate) -> Self {
        self.gate = Some(gate);
        self
    }

    pub(crate) fn for_workspace(&self, workspace: String) -> Self {
        let mut scope = self.clone();
        scope.id.workspace = workspace;
        scope.gate = None;
        scope
    }

    pub(crate) async fn open(&self) -> Result<Pipe> {
        match &self.link {
            Link::Remote(open) => open().await,
            Link::Local => Err(invalid()),
        }
    }

    fn connection(&self) -> Result<Option<Connection>> {
        self.gate
            .as_ref()
            .map(|gate| {
                gate.borrow()
                    .as_ref()
                    .map(|(connection, _)| connection.clone())
                    .ok_or_else(offline)
            })
            .transpose()
    }

    pub fn is_connected(&self) -> bool {
        self.connection().is_ok()
    }

    pub(crate) fn stamp(&self) -> Option<Option<Ticket>> {
        self.connection()
            .ok()
            .map(|connection| connection.map(|c| c.ticket))
    }

    pub fn status(&self, cx: &App, repo: String) -> Task<Result<RepoStatus>> {
        self.query(cx, Call::Status { repo }, |reply| match reply {
            Reply::Status(status) => Ok(status),
            _ => Err(invalid()),
        })
    }

    pub fn working_line_counts(&self, cx: &App, repo: String) -> Task<Result<WorkingLineCounts>> {
        self.compare_line_counts(cx, repo, None)
    }

    pub(crate) fn compare_line_counts(
        &self,
        cx: &App,
        repo: String,
        base: Option<String>,
    ) -> Task<Result<WorkingLineCounts>> {
        self.query(
            cx,
            Call::WorkingLineCounts { repo, base },
            |reply| match reply {
                Reply::WorkingLineCounts(counts) => Ok(counts),
                _ => Err(invalid()),
            },
        )
    }

    pub fn env_overrides(
        &self,
        cx: &App,
        checkout: String,
    ) -> Task<Result<[detached_core::secrets::Profiles; 2]>> {
        self.query(cx, Call::EnvOverrides { checkout }, |reply| match reply {
            Reply::EnvOverrides(layers) => Ok(layers),
            _ => Err(invalid()),
        })
    }

    pub fn check_host_update(&self, cx: &App) -> Task<Result<(HostUpdateTarget, HostStatus)>> {
        let boot = if self.id.is_local() {
            None
        } else if let Some(Some(ticket)) = self.stamp() {
            Some(ticket.boot)
        } else {
            return Task::ready(Err(offline()));
        };
        let target = HostUpdateTarget {
            scope: self.clone(),
            boot,
        };
        self.query(cx, Call::HostUpdateStatus, move |reply| match reply {
            Reply::HostUpdateStatus(status) => Ok((target, status)),
            _ => Err(invalid()),
        })
    }

    pub fn remote_info(&self, cx: &App) -> Task<Result<remote::HostInfo>> {
        self.query(cx, Call::RemoteInfo, |reply| match reply {
            Reply::RemoteInfo(info) => Ok(info),
            _ => Err(invalid()),
        })
    }

    pub fn check_network(&self, cx: &App) -> Task<Result<remote::NetEndpoint>> {
        let check = self.query(cx, Call::CheckNetwork, |reply| match reply {
            Reply::NetworkReport(network) => Ok(network),
            _ => Err(invalid()),
        });
        cx.spawn(async move |cx| within(cx, Duration::from_secs(6), check).await)
    }

    pub fn enroll_relay(
        &self,
        cx: &App,
        url: String,
        id: String,
        code: String,
    ) -> Task<Result<()>> {
        self.edit(cx, Call::EnrollRelay { url, id, code }, written)
    }

    pub fn edit_env(&self, cx: &App, edit: EnvEdit) -> Task<Result<()>> {
        self.edit(cx, Call::EditEnv(edit), written)
    }

    pub fn process_definitions(
        &self,
        cx: &App,
        repo: String,
    ) -> Task<Result<Vec<detached_core::processes::Entry>>> {
        self.query(cx, Call::ProcessDefinitions { repo }, |reply| match reply {
            Reply::ProcessDefinitions(mut entries) => {
                for entry in &mut entries {
                    if let Ok(def) = &mut entry.def {
                        def.name.clone_from(&entry.name);
                    }
                }
                Ok(entries)
            }
            _ => Err(invalid()),
        })
    }

    pub(crate) fn check_scripts(
        &self,
        cx: &App,
        repo: String,
    ) -> Task<Result<Vec<detached_core::processes::scripts::Candidate>>> {
        self.query(cx, Call::CheckScripts { repo }, |reply| match reply {
            Reply::CheckScripts(scripts) => Ok(scripts),
            _ => Err(invalid()),
        })
    }

    pub(crate) fn process_log(
        &self,
        cx: &App,
        repo: String,
        name: String,
    ) -> Task<Result<Vec<String>>> {
        self.query(cx, Call::ProcessLog { repo, name }, |reply| match reply {
            Reply::ProcessLog(lines) => Ok(lines),
            _ => Err(invalid()),
        })
    }

    pub fn edit_process(&self, cx: &App, repo: String, edit: proc::Edit) -> Task<Result<()>> {
        self.edit(cx, Call::EditProcess { repo, edit }, written)
    }

    pub fn read_sharing(&self, cx: &App, repo: String) -> Task<Result<Sharing>> {
        self.query(cx, Call::ReadSharing { repo }, |reply| match reply {
            Reply::Sharing(data) => Ok(data),
            _ => Err(invalid()),
        })
    }

    pub fn work_history(
        &self,
        cx: &App,
    ) -> Task<Result<Vec<detached_core::sessions::finish::Record>>> {
        self.query(cx, Call::WorkHistory, |reply| match reply {
            Reply::WorkHistory(history) => Ok(history),
            _ => Err(invalid()),
        })
    }

    pub fn edit_finish(
        &self,
        cx: &App,
        edit: detached_core::sessions::finish::Edit,
    ) -> Task<Result<detached_core::sessions::finish::Record>> {
        self.edit(cx, Call::EditFinish(edit), |reply| match reply {
            Reply::FinishRecord(record) => Ok(record),
            _ => Err(invalid()),
        })
    }

    pub fn stop_finish_agent(&self, cx: &App, session: String, entry: String) -> Task<Result<()>> {
        self.edit(cx, Call::StopFinishAgent { session, entry }, written)
    }

    pub fn report_manifest(
        &self,
        cx: &App,
        report: detached_core::report::Source,
    ) -> Task<Result<detached_core::report::Manifest>> {
        self.query(cx, Call::ReportManifest(report), |reply| match reply {
            Reply::ReportManifest(report) => Ok(report),
            _ => Err(invalid()),
        })
    }

    pub fn report_chunk(
        &self,
        cx: &App,
        report: detached_core::report::Source,
        part: detached_core::report::Part,
        offset: u64,
    ) -> Task<Result<Vec<u8>>> {
        self.query(
            cx,
            Call::ReportChunk {
                report,
                part,
                offset,
            },
            |reply| match reply {
                Reply::ReportChunk(chunk) => Ok(chunk),
                _ => Err(invalid()),
            },
        )
    }

    pub fn preview_sharing(
        &self,
        cx: &App,
        repo: String,
        item: detached_core::store::Item,
    ) -> Task<Result<detached_core::store::ItemPreview>> {
        self.query(
            cx,
            Call::PreviewSharing { repo, item },
            |reply| match reply {
                Reply::SharingPreview(preview) => Ok(preview),
                _ => Err(invalid()),
            },
        )
    }

    pub fn edit_sharing(&self, cx: &App, edit: SharingEdit) -> Task<Result<()>> {
        self.edit(cx, Call::EditSharing(edit), written)
    }

    pub fn ports(&self, cx: &App) -> Task<Result<Vec<crate::ports::Port>>> {
        self.query(cx, Call::Ports, |reply| match reply {
            Reply::Ports(ports) => Ok(ports),
            _ => Err(invalid()),
        })
    }

    pub fn sessions(
        &self,
        cx: &App,
        workspace: String,
    ) -> Task<Result<Vec<crate::places::SessionPlace>>> {
        self.query(cx, Call::Sessions { workspace }, |reply| match reply {
            Reply::Sessions(sessions) => Ok(sessions),
            _ => Err(invalid()),
        })
    }

    pub(crate) fn query<T: 'static>(
        &self,
        cx: &App,
        call: Call,
        result: impl FnOnce(Reply) -> Result<T> + 'static,
    ) -> Task<Result<T>> {
        let (query, reply) = self.invoke::<()>(cx, call, |_| None, |_, _| {});
        cx.spawn(async move |_| {
            let _query = query;
            result(reply.await?)
        })
    }

    pub fn log(
        &self,
        cx: &App,
        repo: String,
        query: LogQuery,
        on_batch: impl FnMut(Vec<LogRow>, &mut App) + 'static,
    ) -> (QueryId, Task<Result<bool>>) {
        self.stream(
            cx,
            Call::Log { repo, query },
            |reply| match reply {
                Reply::Rows(rows) => Some(std::mem::take(rows)),
                _ => None,
            },
            on_batch,
        )
    }

    fn stream<T: 'static>(
        &self,
        cx: &App,
        call: Call,
        chunk: fn(&mut Reply) -> Option<Vec<T>>,
        on_batch: impl FnMut(Vec<T>, &mut App) + 'static,
    ) -> (QueryId, Task<Result<bool>>) {
        let (query, reply) = self.invoke(cx, call, chunk, on_batch);
        let task = cx.spawn(async move |_| match reply.await? {
            Reply::StreamDone { truncated } => Ok(truncated),
            _ => Err(invalid()),
        });
        (query, task)
    }

    fn invoke<T: 'static>(
        &self,
        cx: &App,
        call: Call,
        chunk: fn(&mut Reply) -> Option<Vec<T>>,
        on_batch: impl FnMut(Vec<T>, &mut App) + 'static,
    ) -> (QueryId, Task<Result<Reply>>) {
        if self.id.is_local() {
            let (op, replies) = dispatch(cx, &self.id, call, false);
            let task = crate::spawn_or(
                cx,
                || Err(crate::app_closed()),
                async move |cx| receive(cx, replies.map(Ok), chunk, on_batch).await,
            );
            return (op, task);
        }
        let scope = self.clone();
        let connection = self.connection();
        let id = request_id();
        let (query, mut cancel) = QueryId::remote(id);
        let task = crate::spawn_or(
            cx,
            || Err(crate::app_closed()),
            async move |cx| {
                let connection = connection?;
                let run = async {
                    let mut pipe = within(cx, OPEN_TIMEOUT, scope.open()).await?;
                    let cancelled = matches!(cancel.try_recv(), Ok(Some(())));
                    let transcript = matches!(call, Call::ChatQuery(ChatQuery::Transcript { .. }));
                    let request = scope.request(id, call, cancelled, connection.as_ref());
                    within(cx, OPEN_TIMEOUT, pipe.send(&request)).await?;
                    let Pipe { mut tx, rx } = pipe;
                    let control = async move {
                        if !cancelled && cancel.await.is_ok() {
                            let _ = tx.send(encode(&Request::Cancel { id })?).await;
                        }
                        pending().await
                    };
                    let cx = &*cx;
                    let replies = stream::unfold(rx, |mut rx| async move {
                        let frame = rx.next().await?;
                        let reply = if transcript {
                            pages::read(frame, &mut rx, cx).await
                        } else {
                            decode(&frame)
                        };
                        Some((reply.and_then(|r| response(id, r)), rx))
                    });
                    let read = receive(cx, replies, chunk, on_batch);
                    pin_mut!(read, control);
                    select(read, control).await.factor_first().0
                };
                until_disconnect(connection.as_ref(), run).await?
            },
        );
        (query, task)
    }

    fn request(
        &self,
        id: u64,
        call: Call,
        cancelled: bool,
        connection: Option<&Connection>,
    ) -> Request {
        Request::Start {
            id,
            workspace: self.id.workspace.clone(),
            version: Version::current(),
            ticket: connection.map(|c| c.ticket.clone()),
            call: Box::new(call),
            cancelled,
        }
    }

    pub(crate) fn cancel_host_op(&self, cx: &App, boot: &str, op: u64) -> Task<WriteOutcome<()>> {
        self.write_call(cx, Some(boot), Call::CancelOp { op }, written)
    }

    pub fn open_pty(&self, cx: &App, cwd: PathBuf) -> Task<WriteOutcome<HostedPty>> {
        self.open_hosted_pty(cx, Call::OpenPty { cwd })
    }

    pub(crate) fn open_hosted_pty(&self, cx: &App, call: Call) -> Task<WriteOutcome<HostedPty>> {
        if self.id.is_local() {
            return self.write_call(cx, None, call, |reply| match reply {
                Reply::PtyOpened(id) => Ok(HostedPty::local(id)),
                _ => Err(invalid()),
            });
        }
        let Some(Some(ticket)) = self.stamp() else {
            return Task::ready(WriteOutcome::Refused(offline()));
        };
        let boot = ticket.boot.clone();
        self.write_call(cx, Some(&ticket.boot), call, move |reply| match reply {
            Reply::PtyOpened(id) => Ok(HostedPty { id, boot }),
            _ => Err(invalid()),
        })
    }

    pub fn close_pty(&self, cx: &App, pty: &HostedPty) -> Task<WriteOutcome<()>> {
        self.write_call(
            cx,
            (!self.id.is_local() && !pty.id.durable()).then_some(&pty.boot),
            Call::ClosePty { pty: pty.id },
            written,
        )
    }

    pub fn attach_pty(
        &self,
        cx: &App,
        pty: &HostedPty,
        offset: u64,
    ) -> Task<std::result::Result<PtyLink, AttachError>> {
        let snapshot_version = pty::Ptys::get(cx).snapshot_version();
        if self.id.is_local() {
            let (client, server) = Pipe::pair();
            let workspace = self.id.workspace.clone();
            let id = pty.id;
            let serve = crate::spawn_or(
                cx,
                || Err(crate::app_closed()),
                async move |cx| {
                    pty::serve(server, workspace, id, offset, snapshot_version, true, cx).await
                },
            );
            return crate::spawn_or(
                cx,
                || Err(AttachError::Disconnected),
                async move |cx| PtyLink::attach(client, None, Some(serve), offset, cx).await,
            );
        }
        let Ok(Some(connection)) = self.connection() else {
            return Task::ready(Err(AttachError::Disconnected));
        };
        if connection.ticket.boot != pty.boot && !pty.id.durable() {
            return Task::ready(Err(AttachError::Unavailable(
                "The host restarted and this terminal ended".into(),
            )));
        }
        let scope = self.clone();
        let request = Request::AttachPty {
            workspace: self.id.workspace.clone(),
            version: Version::current(),
            ticket: connection.ticket.clone(),
            pty: pty.id,
            offset,
            snapshot_version,
            controls: true,
        };
        crate::spawn_or(
            cx,
            || Err(AttachError::Disconnected),
            async move |cx| {
                let open = within(cx, OPEN_TIMEOUT, async {
                    let mut pipe = scope.open().await?;
                    pipe.send(&request).await?;
                    Ok(pipe)
                });
                let pipe = until_disconnect(Some(&connection), open)
                    .await
                    .and_then(std::convert::identity)
                    .map_err(|_| AttachError::Disconnected)?;
                PtyLink::attach(pipe, Some(connection), None, offset, cx).await
            },
        )
    }

    fn write_call<T: 'static>(
        &self,
        cx: &App,
        boot: Option<&str>,
        call: Call,
        result: impl FnOnce(Reply) -> Result<T> + 'static,
    ) -> Task<WriteOutcome<T>> {
        if self.id.is_local() && boot.is_none() {
            let scope = self.id.clone();
            return crate::spawn_or(
                cx,
                || WriteOutcome::Unknown,
                async move |cx| {
                    let done = cx.update(|cx| dispatch_write(call, &scope, false, cx));
                    match done.await.and_then(result) {
                        Ok(value) => WriteOutcome::Confirmed(value),
                        Err(error) => WriteOutcome::Refused(error),
                    }
                },
            );
        }
        let connection = match self.connection() {
            Ok(Some(connection)) if boot.is_none_or(|boot| connection.ticket.boot == boot) => {
                connection
            }
            _ => return Task::ready(WriteOutcome::Refused(offline())),
        };
        let scope = self.clone();
        crate::spawn_or(
            cx,
            || WriteOutcome::Unknown,
            async move |cx| {
                let open = within(cx, OPEN_TIMEOUT, scope.open());
                let mut pipe = match until_disconnect(Some(&connection), open)
                    .await
                    .and_then(|r| r)
                {
                    Ok(pipe) => pipe,
                    Err(error) => return WriteOutcome::Refused(error),
                };
                let id = request_id();
                let request = scope.request(id, call, false, Some(&connection));
                let frame = match encode(&request) {
                    Ok(frame) => frame,
                    Err(error) => return WriteOutcome::Refused(error),
                };
                let run = async {
                    let first = within(cx, ACK_TIMEOUT, async {
                        pipe.tx.send(frame).await.map_err(|_| closed())?;
                        response(id, pipe.recv().await?)
                    })
                    .await?;
                    match first {
                        Reply::Accepted => response(id, pipe.recv().await?),
                        reply => Ok(reply),
                    }
                };
                match until_disconnect(Some(&connection), run).await {
                    Ok(Ok(Reply::Refused(message))) => WriteOutcome::Refused(Error::Other(message)),
                    Ok(Ok(Reply::ProcessExists(name))) => {
                        WriteOutcome::Refused(Error::ProcessExists(name))
                    }
                    Ok(Ok(Reply::DirtyWorktree(error))) => {
                        WriteOutcome::Refused(Error::DirtyWorktree(error))
                    }
                    Ok(Ok(Reply::PartialWorktreeRemoval(error))) => {
                        WriteOutcome::Refused(Error::PartialWorktreeRemoval(error))
                    }
                    Ok(Ok(Reply::Cancelled)) => WriteOutcome::Refused(Error::Cancelled),
                    Ok(Ok(reply)) => {
                        result(reply).map_or(WriteOutcome::Unknown, WriteOutcome::Confirmed)
                    }
                    _ => WriteOutcome::Unknown,
                }
            },
        )
    }

    pub(crate) fn edit<T: 'static>(
        &self,
        cx: &App,
        call: Call,
        decode: impl FnOnce(Reply) -> Result<T> + 'static,
    ) -> Task<Result<T>> {
        let done = self.write_call(cx, None, call, decode);
        cx.spawn(async move |_| match done.await {
            WriteOutcome::Confirmed(value) => Ok(value),
            WriteOutcome::Refused(error) => Err(error),
            WriteOutcome::Unknown => {
                Err(Error::Other("The host did not confirm the outcome".into()))
            }
        })
    }
}

pub(crate) fn written(reply: Reply) -> Result<()> {
    match reply {
        Reply::Written => Ok(()),
        _ => Err(invalid()),
    }
}

fn request_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

async fn until_disconnect<T>(
    connection: Option<&Connection>,
    task: impl Future<Output = T>,
) -> Result<T> {
    if let Some(connection) = connection {
        pin_mut!(task);
        match select(connection.lost.clone(), task).await {
            Either::Left(_) => Err(offline()),
            Either::Right((result, _)) => Ok(result),
        }
    } else {
        Ok(task.await)
    }
}

/// The two directions of an ordered byte stream, carrying complete frames.
pub struct Pipe {
    pub tx: mpsc::Sender<Vec<u8>>,
    pub rx: mpsc::Receiver<Vec<u8>>,
}

impl Pipe {
    pub fn pair() -> (Self, Self) {
        let (a_tx, a_rx) = mpsc::channel(BUFFER);
        let (b_tx, b_rx) = mpsc::channel(BUFFER);
        (Self { tx: a_tx, rx: b_rx }, Self { tx: b_tx, rx: a_rx })
    }

    pub(crate) async fn send(&mut self, value: &impl Serialize) -> Result<()> {
        send(&mut self.tx, value).await
    }

    pub(crate) async fn recv<T: DeserializeOwned>(&mut self) -> Result<T> {
        decode(&self.rx.next().await.ok_or_else(closed)?)
    }
}

pub(crate) async fn send(tx: &mut mpsc::Sender<Vec<u8>>, value: &impl Serialize) -> Result<()> {
    tx.send(encode(value)?).await.map_err(|_| closed())
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Request {
    Start {
        id: u64,
        workspace: String,
        version: Version,
        ticket: Option<Ticket>,
        call: Box<Call>,
        cancelled: bool,
    },
    Cancel {
        id: u64,
    },
    Subscribe {
        workspace: String,
        version: Version,
    },
    Devices {
        version: Version,
        command: devices::Command,
    },
    Knock {
        version: Version,
        code: String,
        name: String,
    },
    AttachPty {
        workspace: String,
        version: Version,
        ticket: Ticket,
        pty: pty::Id,
        offset: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        snapshot_version: Option<String>,
        #[serde(default)]
        controls: bool,
    },
}

#[derive(Serialize, Deserialize)]
struct Response {
    id: u64,
    reply: Reply,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Reply {
    Rows(Vec<LogRow>),
    Matches(Vec<FindMatch>),
    Status(RepoStatus),
    WorkingLineCounts(WorkingLineCounts),
    StreamDone {
        truncated: bool,
    },
    CommitDetails(Box<CommitView>),
    CommitSubjects(Vec<(String, String)>),
    BranchesContaining(Vec<String>),
    CommitUrl(Option<String>),
    QuickOpen(Vec<FileMatch>),
    FileTree(Vec<detached_core::types::FileEntry>),
    PreviewDocs(files::PreviewDocs),
    FileRead(FileRead),
    InlineImage(Option<String>),
    FilePatch(detached_core::git::patch::FilePatch),
    ComparedFiles(
        detached_core::types::CompareBase,
        Vec<detached_core::types::FileChange>,
    ),
    OpenedFiles(Vec<OpenedFile>),
    AvailableFiles(Vec<Location>),
    Forge(Box<ForgeView>),
    JiraRead(Box<JiraView>),
    JiraAccountSaved(detached_core::jira::JiraAccount),
    MrCreated(Box<detached_core::types::MergeRequest>),
    MrFetched(String),
    SessionsForMr(Vec<String>),
    Folders(Folders),
    Branches(detached_core::types::Branches),
    WorktreeRecipe(Option<WorktreeRecipe>),
    SettingsPage(Box<SettingsPage>),
    Skills(detached_core::skills::Skills),
    Plugins(Vec<detached_core::plugins::Plugin>),
    PluginCatalog(Option<detached_core::plugins::catalog::Catalog>),
    PluginRows(Vec<detached_core::plugins::Row>),
    PluginActionPreview(crate::plugins::CommandPreview),
    PluginActionOutput(crate::plugins::ActionResult),
    PluginConsent(Option<Box<detached_core::plugins::Plugin>>),
    PluginSecrets(Vec<String>),
    PluginLog(String),
    PluginMcpTools(Vec<detached_core::plugins::mcp::ToolInfo>),
    PluginUpdate(Option<Box<detached_core::plugins::GitUpdate>>),
    PluginExtDocsSearch(Vec<detached_core::ext_docs::ProviderHits>),
    PluginExtDocGet(Box<detached_core::ext_docs::ExternalDoc>),
    EnvOverrides([detached_core::secrets::Profiles; 2]),
    ProcessDefinitions(Vec<detached_core::processes::Entry>),
    ProcessExists(String),
    CheckScripts(Vec<detached_core::processes::scripts::Candidate>),
    ProcessLog(Vec<String>),
    Ports(Vec<crate::ports::Port>),
    Sessions(Vec<crate::places::SessionPlace>),
    Sharing(Sharing),
    SharingPreview(detached_core::store::ItemPreview),
    WorkHistory(Vec<detached_core::sessions::finish::Record>),
    FinishRecord(detached_core::sessions::finish::Record),
    ReportManifest(detached_core::report::Manifest),
    ReportChunk(Vec<u8>),
    AccountSaved(detached_core::types::Account),
    AccountVerified(detached_core::types::VerifyResult),
    FileSaved(TextWrite),
    WorkspaceEdited(Option<String>),
    BranchEdited(BranchResult),
    Synced(Option<PullResult>),
    WorktreeEdited(String),
    Workset(WorksetReply),
    AcceptanceRows(Vec<detached_core::sessions::acceptance::Row>),
    Limits(detached_core::limits::Snapshot),
    FixPreview(Box<(detached_core::council::run::Preview, String)>),
    ChatOpened(ChatRef),
    ChatHistory(Vec<detached_core::backend::Past>),
    PromptReceipt(Option<crate::session::PromptState>),
    ChatArchive(ArchiveHistory),
    ChatTranscript(Vec<detached_core::backend::Update>),
    ChatAttachments(Vec<std::result::Result<Attachment, String>>),
    CouncilHistory(Box<crate::council::Rounds>),
    CouncilPreview(Box<detached_core::council::run::Preview>),
    CouncilStarted(CouncilRef),
    Accepted,
    Written,
    PtyOpened(pty::Id),
    HostUpdateStatus(HostStatus),
    RemoteInfo(remote::HostInfo),
    NetworkReport(remote::NetEndpoint),
    Cancelled,
    Refused(String),
    DirtyWorktree(String),
    PartialWorktreeRemoval(String),
}

impl From<Error> for Reply {
    fn from(error: Error) -> Self {
        match error {
            Error::Cancelled => Self::Cancelled,
            Error::ProcessExists(name) => Self::ProcessExists(name),
            Error::DirtyWorktree(error) => Self::DirtyWorktree(error),
            Error::PartialWorktreeRemoval(error) => Self::PartialWorktreeRemoval(error),
            error => Self::Refused(error.to_string()),
        }
    }
}

pub(crate) fn closed() -> Error {
    Error::Other("call pipe closed".into())
}

fn offline() -> Error {
    Error::Other("host workspace is disconnected".into())
}

fn response(id: u64, response: Response) -> Result<Reply> {
    if response.id == id {
        Ok(response.reply)
    } else {
        Err(invalid())
    }
}

pub(crate) fn invalid() -> Error {
    Error::Other("invalid call frame".into())
}

pub(crate) fn encode(value: &impl Serialize) -> Result<Vec<u8>> {
    let mut bytes = vec![0; 4];
    serde_json::to_writer(&mut bytes, value)?;
    let len = bytes.len() - 4;
    if len > MAX_FRAME {
        return Err(Error::Other("call frame is too large".into()));
    }
    bytes[..4].copy_from_slice(&(len as u32).to_be_bytes());
    Ok(bytes)
}

fn payload(bytes: &[u8]) -> Result<&[u8]> {
    let (len, body) = bytes.split_first_chunk::<4>().ok_or_else(invalid)?;
    if body.len() != u32::from_be_bytes(*len) as usize || body.len() > MAX_FRAME {
        return Err(invalid());
    }
    Ok(body)
}

pub(crate) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(payload(bytes)?).map_err(|_| invalid())
}

/// The endpoint comes from the authenticated transport.
pub fn serve(cx: &App, pipe: Pipe, endpoint: String) -> Task<Result<()>> {
    serve_peer(cx, pipe, Some(endpoint))
}

pub fn serve_local(cx: &App, pipe: Pipe) -> Task<Result<()>> {
    serve_peer(cx, pipe, None)
}

fn serve_peer(cx: &App, pipe: Pipe, peer: Option<String>) -> Task<Result<()>> {
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| serve_request(cx, pipe, peer).await,
    )
}

async fn serve_request(cx: &AsyncApp, mut pipe: Pipe, peer: Option<String>) -> Result<()> {
    let first = within(cx, OPEN_TIMEOUT, pipe.recv()).await?;
    let first = match first {
        Request::Knock {
            version,
            code,
            name,
        } => {
            return remote::serve_knock(pipe, peer, version, code, name, cx).await;
        }
        Request::Devices { version, command } => {
            let reply = if version.compatible() {
                cx.update(|cx| devices::execute(cx, peer, command)).await
            } else {
                Err(invalid())
            };
            let reply = reply.map_err(|error| error.to_string());
            return within(cx, OPEN_TIMEOUT, pipe.send(&reply)).await;
        }
        first => first,
    };
    if peer.is_some() {
        devices::ready(cx).await?;
    }
    let check = || cx.update(|cx| peer.as_deref().map_or(Ok(()), |id| devices::access(cx, id)));
    let first = match first {
        Request::Subscribe { workspace, version } => {
            if let Err(access) = check() {
                let reply = remote::Welcome::Refused { refused: access };
                return within(cx, OPEN_TIMEOUT, pipe.send(&reply)).await;
            }
            return remote::subscribe(pipe, workspace, version, peer, cx).await;
        }
        Request::AttachPty {
            workspace,
            version,
            ticket,
            pty,
            offset,
            snapshot_version,
            controls,
        } => {
            let scope = ScopeId::local(workspace.clone());
            if let Err(access) = check() {
                let reply = Err::<(), _>(Error::from(access).to_string());
                return within(cx, OPEN_TIMEOUT, pipe.send(&reply)).await;
            }
            let connection =
                cx.update(|cx| remote::host_connection(&ticket, &scope, peer.as_deref(), cx));
            if let Some(connection) = connection
                && version.compatible()
            {
                let attachment =
                    pty::serve(pipe, workspace, pty, offset, snapshot_version, controls, cx);
                return until_disconnect(Some(&connection), attachment).await?;
            }
            return Err(offline());
        }
        first => first,
    };
    let Request::Start {
        id,
        workspace,
        version,
        ticket,
        call,
        mut cancelled,
    } = first
    else {
        return Err(invalid());
    };
    let scope = ScopeId::local(workspace);
    let connection = ticket.as_ref().and_then(|ticket| {
        cx.update(|cx| remote::host_connection(ticket, &scope, peer.as_deref(), cx))
    });
    let refusal = if let Err(access) = check() {
        Some(Error::from(access).to_string())
    } else if !version.compatible() {
        Some("host protocol version differs".into())
    } else if (peer.is_some()
        || ticket.is_some()
        || call.is_write()
        || matches!(
            call.as_ref(),
            Call::ReportManifest(_) | Call::ReportChunk { .. }
        ))
        && connection.is_none()
    {
        Some("host workspace subscription expired".into())
    } else if let Call::CouncilHistory { repo, .. } | Call::PreviewSharing { repo, .. } =
        call.as_ref()
        && !cx.update(|cx| council::repo_in(&scope, repo, cx))
    {
        Some("Repository is outside this workspace".into())
    } else {
        None
    };
    if let Some(message) = refusal {
        let reply = Reply::Refused(message);
        return within(cx, OPEN_TIMEOUT, pipe.send(&Response { id, reply })).await;
    }
    let Pipe { mut tx, mut rx } = pipe;
    match rx.try_recv() {
        Ok(frame) => {
            check_cancel(&frame, id)?;
            cancelled = true;
        }
        Err(mpsc::TryRecvError::Empty) => {}
        Err(mpsc::TryRecvError::Closed) => return Err(closed()),
    }
    if call.is_write() {
        if cancelled {
            return Err(invalid());
        }
        let (ack, wait) = oneshot::channel();
        // The reply pipe can close before accepted work finishes.
        cx.update(|cx| {
            let work = dispatch_write(*call, &scope, true, cx);
            crate::spawn(cx, async move |_| {
                let _ = ack.send(work.await);
            })
            .detach();
        });
        let send = async {
            tx.send(encode(&Response {
                id,
                reply: Reply::Accepted,
            })?)
            .await
            .map_err(|_| closed())?;
            let reply = wait
                .await
                .map_err(|_| closed())?
                .unwrap_or_else(Reply::from);
            tx.send(encode(&Response { id, reply })?)
                .await
                .map_err(|_| closed())
        };
        pin_mut!(send);
        let run = async {
            match select(rx.next(), send).await {
                Either::Left(_) => Err(closed()),
                Either::Right((result, _)) => result,
            }
        };
        return until_disconnect(connection.as_ref(), run).await?;
    }
    let (op, replies) = cx.update(|cx| dispatch(cx, &scope, *call, cancelled));
    let control = async {
        while let Some(frame) = rx.next().await {
            check_cancel(&frame, id)?;
            op.cancel();
        }
        Err(closed())
    };
    let send = async {
        pin_mut!(replies);
        while let Some(reply) = replies.next().await {
            if matches!(reply, Reply::ChatTranscript(_)) {
                pages::send(&mut tx, &Response { id, reply }, cx).await?;
                continue;
            }
            let frame = match encode(&Response { id, reply }) {
                Ok(frame) => frame,
                Err(error) => {
                    op.cancel();
                    let reply = error.into();
                    return tx
                        .send(encode(&Response { id, reply })?)
                        .await
                        .map_err(|_| closed());
                }
            };
            tx.send(frame).await.map_err(|_| closed())?;
        }
        Ok(())
    };
    pin_mut!(control, send);
    let run = async { select(control, send).await.factor_first().0 };
    until_disconnect(connection.as_ref(), run).await?
}

fn dispatch_write(call: Call, scope: &ScopeId, remote: bool, cx: &mut App) -> Task<Result<Reply>> {
    match call {
        Call::SaveFile { source, text, base } => files::save(source, text, Some(base), scope, cx),
        Call::EditFileSettings(edit) => files::edit_settings(edit, cx),
        Call::EditSettings(edit) => settings::edit(edit, cx),
        Call::EditSkills(edit) => {
            let core = crate::core(cx).clone();
            blocking::run(cx, move || {
                core.change_block(
                    detached_core::skills::BLOCK,
                    |c: &mut detached_core::skills::Config| match edit {
                        crate::skills::Edit::Agents(agents) => c.agents = agents,
                        crate::skills::Edit::Toggle { key, on } => {
                            if on {
                                c.disabled.remove(&key);
                            } else {
                                c.disabled.insert(key);
                            }
                        }
                    },
                )?;
                Ok(Reply::Written)
            })
        }
        Call::EditPlugin(edit) => crate::plugins::change(edit, scope, remote, cx),
        Call::SavePluginSecrets {
            scope: target,
            id,
            vars,
        } => crate::plugins::save_secrets(&scope.workspace, target, &id, vars, cx),
        Call::RunPluginAction {
            tab,
            action,
            row,
            preview,
        } => crate::plugins::run(cx, scope, tab, action, row, preview),
        Call::RunPluginGlobalAction {
            target,
            title,
            preview,
        } => crate::plugins::run_global(cx, scope, target, title, preview),
        Call::OpenPluginTui(tab) => crate::plugins::open_tui(tab, scope, cx),
        Call::EditAgents(edit) => crate::agents::edit(edit, cx),
        Call::OpenAgentTerminal { cwd, id, install } => {
            crate::agents::open_terminal(cwd, id, install, scope, cx)
        }
        Call::EditEnv(edit) => {
            let core = crate::core(cx).clone();
            blocking::run(cx, move || {
                crate::secrets::edit(&core, edit).map(|()| Reply::Written)
            })
        }
        Call::EditFinish(edit) => {
            let core = crate::core(cx).clone();
            let workspace = scope.workspace.clone();
            let done = blocking::run(cx, move || {
                detached_core::sessions::finish::edit(&core, &workspace, edit)
            });
            let ws = scope.workspace.clone();
            crate::spawn_or(
                cx,
                || Err(crate::app_closed()),
                async move |cx| {
                    let record = done.await?;
                    if record.completed.is_some() {
                        cx.update(|cx| crate::hooks::finish_completed(&ws, &record, cx));
                    }
                    Ok(Reply::FinishRecord(record))
                },
            )
        }
        Call::StopFinishAgent {
            session: workset,
            entry,
        } => {
            let ready = crate::session::all(cx).find(|agent| {
                let run = agent.read(cx);
                run.workspace() == scope
                    && run.entry_id() == entry
                    && run
                        .who
                        .workset
                        .as_ref()
                        .map_or(workset == detached_core::sessions::MAIN, |(ws, id)| {
                            ws == &scope.workspace && id == &workset
                        })
            });
            if let Some(agent) = ready {
                crate::inbox::stop_for_finish(cx, &agent);
            }
            Task::ready(Ok(Reply::Written))
        }
        Call::EditProcess { repo, edit } => {
            let done = proc::edit(cx, scope, repo, edit);
            cx.spawn(async move |_| done.await.map(|()| Reply::Written))
        }
        Call::EditSharing(edit) => {
            let repo = edit.repo().map(str::to_owned);
            let core = crate::core(cx).clone();
            let done = blocking::run(cx, move || crate::sharing::edit(&core, edit));
            let scope = scope.clone();
            crate::spawn_or(
                cx,
                || Err(crate::app_closed()),
                async move |cx| {
                    let result = done.await;
                    if let Some(repo) = repo {
                        cx.update(|cx| crate::invalidate::status_in(cx, &scope, &repo).detach());
                    }
                    result.map(|()| Reply::Written)
                },
            )
        }
        Call::EditWorkspace(edit) => repos::edit_workspace(edit, scope, cx),
        Call::EditBranch { repo, edit } => repos::edit_branch(repo, edit, scope, cx),
        Call::Sync { repo, op } => git::sync(repo, op, scope, cx),
        Call::EditWorktree { repo, edit } => git::edit_worktree(repo, edit, scope, cx),
        Call::AcceptSession { id, rows, action } => {
            let done = crate::workset::acceptance::start(cx, scope.clone(), id, rows, action);
            cx.spawn(async move |_| done.await.map(|()| Reply::Written))
        }
        Call::DraftAcceptance { id, draft } => review::draft(scope.clone(), id, draft, cx),
        Call::FixAction { finding, action } => review::fix(finding, action, scope, remote, cx),
        Call::EditSession(edit) => worksets::edit(edit, scope, cx),
        Call::RunWorkset { tag, run } => worksets::run(run, tag, scope, cx),
        Call::OpenChat(open) => chat::open(open, scope, cx),
        Call::StopAgent(entry) => chat::stop_agent(entry, scope, cx),
        Call::ChatAction { chat, action } => chat::action(chat, action, scope, cx),
        Call::AnswerAsk { entry, id, answer } => chat::answer(entry, id, answer, scope, cx),
        Call::EditChatHistory(edit) => chat::history_edit(edit, scope, cx),
        Call::RetitleChat { id, title } => {
            let done = crate::session::retitle(id, title, cx);
            cx.spawn(async move |_| done.await.map(|_| Reply::Written))
        }
        call @ (Call::StartCouncil(_)
        | Call::PreviewCouncil(_)
        | Call::AcceptCouncil(_)
        | Call::MarkCouncilBranch(_)
        | Call::CouncilAction { .. }) => council::edit(call, scope, remote, cx),
        Call::CreateMr {
            repo,
            input,
            source,
        } => forge::create(repo, input, *source, scope, cx),
        Call::EditForge { repo, edit } => forge::edit(repo, edit, scope, cx),
        Call::JiraEdit(edit) => jira::edit(edit, scope, cx),
        Call::FetchMr {
            repo,
            project,
            number,
        } => forge::fetch(repo, project, number, scope, cx),
        Call::CancelOp { op } => {
            if Activity::global(cx)
                .read(cx)
                .ops_in(scope)
                .any(|current| current.id == op)
            {
                Activity::cancel_op(op, cx);
                Task::ready(Ok(Reply::Written))
            } else {
                Task::ready(Err(Error::Other("host operation has ended".into())))
            }
        }
        Call::OpenPty { cwd } => {
            let ptys = Ptys::get(cx);
            let core = crate::core(cx).clone();
            let workspace = scope.workspace.clone();
            blocking::run(cx, move || {
                let id = ptys.open_shell(workspace, cwd, None, core.env().display)?;
                Ok(Reply::PtyOpened(id))
            })
        }
        Call::ClosePty { pty } => {
            let ptys = Ptys::get(cx);
            let workspace = scope.workspace.clone();
            blocking::run(cx, move || {
                ptys.close(&workspace, pty).map(|()| Reply::Written)
            })
        }
        Call::HostUpdate { action } => {
            let done = update::host_action(scope.clone(), action, cx);
            cx.spawn(async move |_| done.await.map(|()| Reply::Written))
        }
        Call::EnrollRelay { url, id, code } => {
            let done = remote::enroll_relay(cx, url, id, code);
            cx.spawn(async move |_| done.await.map(|()| Reply::Written))
        }
        #[cfg(test)]
        Call::TestWrite => {
            let done = tests::test_write(cx, scope);
            cx.spawn(async move |_| done.await.map(|()| Reply::Written))
        }
        _ => unreachable!("a write call was checked before dispatch"),
    }
}

fn check_cancel(frame: &[u8], id: u64) -> Result<()> {
    match decode(frame)? {
        Request::Cancel { id: request } if request == id => Ok(()),
        _ => Err(invalid()),
    }
}

fn dispatch(
    cx: &App,
    scope: &ScopeId,
    call: Call,
    cancelled: bool,
) -> (QueryId, impl Stream<Item = Reply> + use<>) {
    let (wake, stop) = AbortHandle::new_pair();
    let op = QueryId::local(cx, Some(wake));
    if cancelled {
        op.cancel();
    }
    let core = crate::core(cx).clone();
    let id = op.id;
    let (tx, rx) = mpsc::channel(BUFFER);
    if matches!(&call, Call::CheckNetwork) {
        core.ops.finish(id);
        let check = if cancelled {
            Task::ready(Err(Error::Cancelled))
        } else {
            remote::check_network(cx)
        };
        let done = cx.spawn(async move |_| match Abortable::new(check, stop).await {
            Ok(Ok(network)) => Reply::NetworkReport(network),
            Ok(Err(error)) => error.into(),
            Err(_) => Reply::Cancelled,
        });
        return (op, rx.chain(stream::once(done)));
    }
    if let Call::PromptReceipt { chat, receipt } = &call {
        core.ops.finish(id);
        let reply = if cancelled {
            Reply::Cancelled
        } else if let Some(chat) = crate::chat::by_id(scope, chat, cx) {
            Reply::PromptReceipt(chat.read(cx).prompt_state(receipt, cx))
        } else {
            Reply::Refused("The conversation is no longer open on the host".into())
        };
        return (op, rx.chain(stream::once(Task::ready(reply))));
    }
    let cancel = core.ops.start(id);
    let host_status = matches!(&call, Call::HostUpdateStatus).then(|| update::host_status(cx));
    let remote_info = matches!(&call, Call::RemoteInfo).then(|| remote::host_info(cx));
    let sessions = match call {
        Call::SessionsForMr { .. } => Workspace::get(cx).sessions_in(scope).to_vec(),
        _ => vec![],
    };
    let log = match &call {
        Call::ProcessLog { repo, name } if !cancelled => proc::log_tail(cx, scope, repo, name),
        _ => vec![],
    };
    let ports =
        (matches!(&call, Call::Ports) && !cancelled).then(|| crate::ports::Snapshot::capture(cx));
    let session_counts = match &call {
        Call::Sessions { workspace } if !cancelled => Some(crate::places::Counts::capture(
            &ScopeId::local(workspace.clone()),
            cx,
        )),
        _ => None,
    };
    let forge_obs = match &call {
        Call::Forge {
            repo,
            read: forge::ForgeRead::Mrs(filter),
        } => Some((repo.clone(), Some(filter.clone()))),
        Call::Forge {
            repo,
            read:
                forge::ForgeRead::Pipelines { .. }
                | forge::ForgeRead::CurrentMr
                | forge::ForgeRead::Mr(_),
        } => Some((repo.clone(), None)),
        _ => None,
    };
    let catalog_source = matches!(&call, Call::PluginCatalog { .. }).then(|| {
        cx.try_global::<crate::plugins::CatalogSource>()
            .cloned()
            .unwrap_or_default()
    });
    let workspace = scope.workspace.clone();
    let forge_ws = workspace.clone();
    let done = blocking::run(cx, move || {
        let result = if cancel.load(Ordering::SeqCst) {
            Err(Error::Cancelled)
        } else {
            match call {
                Call::Status { repo } => api::repo_status(&core, &repo).map(Reply::Status),
                Call::WorkingLineCounts { repo, base } => match base {
                    Some(base) => api::compare_line_counts(&core, &repo, &base),
                    None => api::working_line_counts(&core, &repo),
                }
                .map(Reply::WorkingLineCounts),
                Call::Log { repo, query } => {
                    history::log(&repo, &query, StreamOutput::new(&core, id, tx, stop))
                }
                Call::CommitDetails {
                    repo,
                    shas,
                    comparison,
                } => history::details(&core, &repo, &shas, comparison),
                Call::CommitSubjects { repo, shas } => {
                    api::commit_subjects(&core, &repo, &shas).map(Reply::CommitSubjects)
                }
                Call::BranchesContaining { repo, sha } => {
                    api::branches_containing(&core, &repo, &sha).map(Reply::BranchesContaining)
                }
                Call::CommitUrl { repo, sha } => {
                    api::commit_url(&core, &repo, &sha).map(Reply::CommitUrl)
                }
                Call::Find { repos, rev, query } => history::find(
                    &repos,
                    rev.as_deref(),
                    &query,
                    StreamOutput::new(&core, id, tx, stop),
                ),
                Call::QuickOpen {
                    repos,
                    rev,
                    query,
                    limit,
                } => api::quick_open(&core, &repos, rev.as_deref(), &query, limit)
                    .map(Reply::QuickOpen),
                Call::FileTree { repo, rev, dir } => {
                    files::tree(&core, &repo, rev.as_deref(), dir.as_deref())
                }
                Call::ReadFile { source, image } => files::read(&core, source, image),
                Call::PreviewDocs(repo) => files::preview_docs(&repo),
                Call::InlineImage { root, rev, path } => {
                    files::inline_image(&core, &root, rev.as_deref(), &path)
                }
                Call::FilePatch(doc) => files::patch(&core, doc),
                Call::CompareFiles { repo, base } => files::compare(&core, &repo, &base),
                Call::ResolveFiles { paths, places } => Ok(Reply::OpenedFiles(
                    paths
                        .iter()
                        .filter_map(|path| files::resolve(path, &places))
                        .collect(),
                )),
                Call::AvailableFiles(mut files) => {
                    files.retain(crate::nav::file_available);
                    Ok(Reply::AvailableFiles(files))
                }
                Call::Forge { repo, read } => forge::read(&core, &repo, read),
                Call::JiraRead(read) => jira::read(&core, &workspace, read),
                Call::SessionsForMr { number } => Ok(Reply::SessionsForMr(api::sessions_for_mr(
                    &core, &sessions, number, id,
                ))),
                Call::ReadSettings { repo } => Ok(settings::read(&core, repo.as_deref())),
                Call::Skills { repo } => {
                    let ws = (!workspace.is_empty()).then_some(workspace.as_str());
                    detached_core::skills::Skills::load_in(&core, ws, repo.as_deref())
                        .map(Reply::Skills)
                }
                Call::Plugins => crate::plugins::read(&core, &workspace),
                Call::PluginCatalog { fetch } => {
                    crate::plugins::read_catalog(&core, &catalog_source.unwrap_or_default(), fetch)
                }
                Call::PluginRows(tab) => crate::plugins::read_rows(&core, &workspace, tab, &cancel),
                Call::PluginActionPreview { tab, action, row } => {
                    crate::plugins::preview(&core, &workspace, tab, action, row)
                }
                Call::PluginSecrets { scope, id } => {
                    crate::plugins::read_secrets(&core, &workspace, scope, &id)
                }
                Call::PluginLog { scope, id } => {
                    crate::plugins::read_log(&core, &workspace, scope, &id)
                }
                Call::TestPluginMcp(install) => {
                    crate::plugins::test_mcp(&core, &workspace, install, &cancel)
                }
                Call::PluginGlobalActionPreview(target) => {
                    crate::plugins::preview_global(&core, &workspace, target)
                }
                Call::CheckPluginUpdate(target) => {
                    crate::plugins::check_update(&core, &workspace, target, &cancel)
                }
                Call::PluginExtDocsSearch {
                    query,
                    provider,
                    limit,
                } => crate::plugins::search_ext_docs(
                    &core,
                    &workspace,
                    &query,
                    provider.as_deref(),
                    limit,
                    &cancel,
                ),
                Call::PluginExtDocGet { provider, id } => {
                    crate::plugins::get_ext_doc(&core, &workspace, &provider, &id, &cancel)
                }
                Call::EnvOverrides { checkout } => {
                    detached_core::secrets::overrides(&core, checkout.as_ref())
                        .map(Reply::EnvOverrides)
                }
                Call::ProcessDefinitions { repo } => {
                    detached_core::processes::list(&core, repo.as_ref())
                        .map(Reply::ProcessDefinitions)
                }
                Call::CheckScripts { repo } => {
                    detached_core::processes::scripts::candidates(repo.as_ref())
                        .map(Reply::CheckScripts)
                }
                Call::ProcessLog { .. } => Ok(Reply::ProcessLog(log)),
                Call::Ports => match ports {
                    Some(ports) => ports.collect().map(Reply::Ports),
                    None => Err(Error::Cancelled),
                },
                Call::Sessions { workspace } => match session_counts {
                    Some(counts) => {
                        crate::places::list(&core, &workspace, counts).map(Reply::Sessions)
                    }
                    None => Err(Error::Cancelled),
                },
                Call::ReadSharing { repo } => {
                    crate::sharing::read(&core, &repo).map(Reply::Sharing)
                }
                Call::WorkHistory => {
                    detached_core::sessions::finish::list(&core, &workspace).map(Reply::WorkHistory)
                }
                Call::ReportManifest(report) => {
                    detached_core::report::manifest(&core, &workspace, &report)
                        .map(Reply::ReportManifest)
                }
                Call::ReportChunk {
                    report,
                    part,
                    offset,
                } => detached_core::report::chunk(&core, &workspace, &report, &part, offset)
                    .map(Reply::ReportChunk),
                Call::PreviewSharing { repo, item } => {
                    if item.scope == detached_core::store::Scope::Personal {
                        Err(Error::Other("This item does not need acceptance.".into()))
                    } else {
                        detached_core::store::RepoStore::open(&core, repo.as_ref())
                            .and_then(|store| store.preview(&core, &item))
                            .map(Reply::SharingPreview)
                    }
                }
                Call::VerifyAccount(id) => {
                    api::verify_account(&core, &id).map(Reply::AccountVerified)
                }
                Call::Folders { path } => api::browse_folders(&core, path).map(Reply::Folders),
                Call::Branches { repo } => api::list_branches(&core, &repo).map(Reply::Branches),
                Call::WorktreeRecipe { repo } => git::worktree_recipe(&core, &repo),
                Call::HostUpdateStatus => {
                    host_status.expect("host status request")().map(Reply::HostUpdateStatus)
                }
                Call::RemoteInfo => {
                    Ok(Reply::RemoteInfo(remote_info.expect("remote info request")))
                }
                Call::PreviewAcceptance(id) => review::preview(&core, &workspace, &id),
                Call::ReadLimits => detached_core::limits::Snapshot::load(&core).map(Reply::Limits),
                Call::WorksetQuery(query) => worksets::query(&core, &workspace, query),
                Call::ChatQuery(query) => chat::query(&core, &workspace, query),
                Call::CouncilHistory { repo, read_only } => {
                    crate::council::history(&core, &repo, read_only)
                        .map(|rounds| Reply::CouncilHistory(Box::new(rounds)))
                }
                _ => unreachable!("a query call was checked before dispatch"),
            }
        };
        core.ops.finish(id);
        if cancel.load(Ordering::SeqCst) {
            Reply::Cancelled
        } else {
            result.unwrap_or_else(Reply::from)
        }
    });
    let done = if let Some((repo, filter)) = forge_obs {
        crate::spawn_or(
            cx,
            || Reply::Cancelled,
            async move |cx| {
                let reply = done.await;
                if let Reply::Forge(view) = &reply {
                    cx.update(|cx| {
                        crate::hooks::observe_forge(&forge_ws, &repo, filter.as_ref(), view, cx)
                    });
                }
                reply
            },
        )
    } else {
        done
    };
    (op, rx.chain(stream::once(done)))
}

struct StreamOutput<'a> {
    core: &'a AppState,
    id: u64,
    tx: mpsc::Sender<Reply>,
    stop: Abortable<std::future::Pending<()>>,
    result: Result<Reply>,
}

impl<'a> StreamOutput<'a> {
    fn new(core: &'a AppState, id: u64, tx: mpsc::Sender<Reply>, stop: AbortRegistration) -> Self {
        Self {
            core,
            id,
            tx,
            stop: Abortable::new(pending(), stop),
            result: Err(invalid()),
        }
    }

    fn send(&mut self, chunk: Reply) {
        let sent = futures::executor::block_on(select(&mut self.stop, self.tx.send(chunk)));
        if !matches!(sent, Either::Right((Ok(()), _))) {
            self.core.ops.cancel(self.id);
        }
    }
}

async fn receive<T>(
    cx: &AsyncApp,
    replies: impl Stream<Item = Result<Reply>>,
    chunk: fn(&mut Reply) -> Option<Vec<T>>,
    mut on_batch: impl FnMut(Vec<T>, &mut App),
) -> Result<Reply> {
    pin_mut!(replies);
    let mut next = replies.next().await;
    loop {
        let frame = cx.background_executor().timer(blocking::FRAME);
        pin_mut!(frame);
        let mut batch = Vec::new();
        let done = loop {
            let mut reply = match next.take() {
                Some(Ok(reply)) => reply,
                Some(Err(error)) => break Some(Err(error)),
                None => break Some(Err(closed())),
            };
            let Some(rows) = chunk(&mut reply) else {
                break Some(match reply {
                    Reply::Cancelled => Err(Error::Cancelled),
                    Reply::Refused(message) => Err(Error::Other(message)),
                    reply => Ok(reply),
                });
            };
            batch.extend(rows);
            if batch.len() >= BATCH_ITEMS {
                (&mut frame).await;
                break None;
            }
            match select(&mut frame, replies.next()).await {
                Either::Left(_) => break None,
                Either::Right((reply, _)) => next = reply,
            }
        };
        if !batch.is_empty() {
            if done.is_some() {
                frame.await;
            }
            cx.update(|cx| on_batch(batch, cx));
        }
        if let Some(result) = done {
            return result;
        }
        next = replies.next().await;
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fmt::Write;
    use std::path::PathBuf;
    use std::sync::{Arc, mpsc as sync};

    use detached_core::git::runner::{self, Kind, Opts};
    use detached_core::git::testutil::Sandbox;
    use detached_core::types::LogRefs;
    use gpui::{Global, TestAppContext};

    use super::*;
    use crate::remote::{LinkState, Remote};
    use crate::workspace::Workspace;

    #[cfg(unix)]
    #[gpui::test]
    fn a_host_pty_keeps_its_shell_and_size_when_the_client_leaves(cx: &mut TestAppContext) {
        use std::cell::Cell;

        use detached_core::proc::pty::{CommandBuilder, PtySize};

        let mut host = cx.new_app();
        let host_dir = crate::boot(&mut host);
        let _client = crate::boot(cx);
        let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
        let connect = |cx: &mut TestAppContext| {
            let remote = host.read(|host| {
                cx.update(|cx| Remote::loopback("home".into(), workspace.clone(), host, cx))
            });
            crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
            let scope = cx.read(|cx| remote.read(cx).scope().clone());
            (remote, scope)
        };
        let (remote, scope) = connect(cx);
        let started = host.read(|cx| {
            let ptys = Ptys::get(cx);
            ptys.set_emulator(|_| {
                Ok(crate::pty::Emulator {
                    change: Box::new(|_| {}),
                    snapshot: None,
                })
            });
            let workspace = workspace.clone();
            let cwd = host_dir.path().to_path_buf();
            blocking::run(cx, move || {
                let mut command = CommandBuilder::new("/bin/sh");
                command.args([
                    "-c",
                    "stty -echo
                     n=0
                     while IFS= read -r line; do
                         n=$((n+1))
                         printf 'reply %s %s %s\\n' \"$n\" \"$line\" \"$(stty size)\"
                     done",
                ]);
                ptys.open_shell(workspace, cwd, Some(command), None)
            })
        });
        let foreground = cx.foreground_executor().clone();
        let pty = HostedPty {
            id: foreground.block_test(started).unwrap(),
            boot: scope.stamp().flatten().unwrap().boot,
        };
        assert_eq!(
            host.read(|cx| Ptys::get(cx).cwd(pty.id.as_u64()))
                .as_deref(),
            Some(host_dir.path())
        );
        assert!(cx.read(|cx| Ptys::get(cx).cwd(pty.id.as_u64())).is_none());
        assert!(
            host.read(|cx| Ptys::get(cx).close("other", pty.id))
                .is_err()
        );

        let attach = |cx: &TestAppContext, scope: &Scope, offset| {
            let task = cx.read(|cx| scope.attach_pty(cx, &pty, offset));
            foreground.block_test(task).unwrap()
        };
        let mut link = attach(cx, &scope, 0);
        assert!(link.input().is_none());
        assert!(
            foreground
                .block_test(link.send(pty::Control::Input(vec![b'x'])))
                .is_err()
        );
        assert!(matches!(
            foreground.block_test(link.recv()).unwrap(),
            pty::Event::Ready { next: 0 }
        ));
        assert!(matches!(
            foreground.block_test(link.recv()).unwrap(),
            pty::Event::Leader(true)
        ));
        let oversized = || pty::Control::Input(vec![b'x'; pty::INPUT_BYTES + 1]);
        assert!(link.input().unwrap().try_send(oversized()).is_err());
        foreground.block_test(link.send(oversized())).unwrap();
        assert!(matches!(
            foreground.block_test(link.recv()).unwrap(),
            pty::Event::InputRefused(error) if error.contains("input queue is full")
        ));
        let mut viewer = attach(cx, &scope, 0);
        assert!(matches!(
            foreground.block_test(viewer.recv()).unwrap(),
            pty::Event::Ready { next: 0 }
        ));
        assert!(matches!(
            foreground.block_test(viewer.recv()).unwrap(),
            pty::Event::Leader(false)
        ));
        foreground
            .block_test(viewer.send(pty::Control::Input(b"observer\n".to_vec())))
            .unwrap();
        assert!(matches!(
            foreground.block_test(viewer.recv()).unwrap(),
            pty::Event::InputRefused(error) if error.contains("Another viewer")
        ));
        foreground
            .block_test(viewer.send(pty::Control::TakeControl))
            .unwrap();
        assert!(matches!(
            foreground.block_test(viewer.recv()).unwrap(),
            pty::Event::Leader(true)
        ));
        assert!(matches!(
            foreground.block_test(link.recv()).unwrap(),
            pty::Event::Leader(false)
        ));
        drop(viewer);
        assert!(matches!(
            foreground.block_test(link.recv()).unwrap(),
            pty::Event::Leader(true)
        ));
        let mut legacy = foreground.block_test(scope.open()).unwrap();
        let request = Request::AttachPty {
            workspace: workspace.clone(),
            version: Version::current(),
            ticket: scope.connection().unwrap().unwrap().ticket,
            pty: pty.id,
            offset: 0,
            snapshot_version: None,
            controls: false,
        };
        foreground.block_test(legacy.send(&request)).unwrap();
        foreground
            .block_test(legacy.recv::<std::result::Result<(), String>>())
            .unwrap()
            .unwrap();
        assert!(matches!(
            foreground.block_test(legacy.recv::<pty::Event>()).unwrap(),
            pty::Event::Ready { next: 0 }
        ));
        let size = PtySize {
            rows: 31,
            cols: 92,
            pixel_width: 736,
            pixel_height: 496,
        };
        foreground.block_test(link.send(size.into())).unwrap();
        assert!(matches!(
            foreground.block_test(legacy.recv::<pty::Event>()).unwrap(),
            pty::Event::Changed { offset: 0, .. }
        ));
        drop(legacy);
        let send_and_read = |cx: &mut TestAppContext,
                             mut link: PtyLink,
                             input: &'static str,
                             expected: &'static str| {
            let mut writer = link.input().unwrap();
            for byte in input.bytes() {
                writer.try_send(pty::Control::Input(vec![byte])).unwrap();
            }
            let done = Rc::new(Cell::new(false));
            let finished = done.clone();
            let reply = cx.read(|cx| {
                cx.spawn(async move |_| {
                    let result: Result<()> = async {
                        let mut output = Vec::new();
                        loop {
                            match link.recv().await? {
                                pty::Event::Changed {
                                    change: pty::Change::Output(bytes),
                                    ..
                                } => {
                                    output.extend(bytes);
                                    if String::from_utf8_lossy(&output).contains(expected) {
                                        return Ok(());
                                    }
                                }
                                pty::Event::Exited => {
                                    return Err(Error::Other(format!(
                                        "PTY exited before printing {expected}"
                                    )));
                                }
                                _ => {}
                            }
                        }
                    }
                    .await;
                    finished.set(true);
                    result.map(|()| link)
                })
            });
            crate::wait_until(cx, |_| done.get());
            foreground.block_test(reply).unwrap()
        };
        let link = send_and_read(cx, link, "alpha\n", "reply 1 alpha 31 92");
        let next = link.next;
        drop(link);
        drop(remote);
        cx.update(|_| ());
        cx.run_until_parked();
        let offline = cx.read(|cx| scope.close_pty(cx, &pty));
        assert!(matches!(
            foreground.block_test(offline),
            WriteOutcome::Refused(_)
        ));

        let (_remote, scope) = connect(cx);
        let unavailable = cx.read(|cx| scope.attach_pty(cx, &pty, u64::MAX));
        assert!(matches!(
            foreground.block_test(unavailable),
            Err(AttachError::Unavailable(_))
        ));
        let mut fresh = attach(cx, &scope, 0);
        assert!(matches!(
            foreground.block_test(fresh.recv()).unwrap(),
            pty::Event::Changed { offset: 0, change: pty::Change::Resize(recorded) }
                if recorded == pty::Size::from(size)
        ));
        drop(fresh);
        let mut link = attach(cx, &scope, next);
        loop {
            match foreground.block_test(link.recv()).unwrap() {
                pty::Event::Ready { next: replay_end } => {
                    assert!(replay_end >= next);
                    break;
                }
                pty::Event::Changed { offset, .. } => assert!(offset >= next),
                pty::Event::Exited => panic!("PTY exited during replay"),
                pty::Event::InputRefused(error) => panic!("{error}"),
                pty::Event::Leader(_) => {}
                pty::Event::Snapshot { .. } => panic!("unexpected snapshot"),
            }
        }
        let mut link = send_and_read(cx, link, "beta\n", "reply 2 beta 31 92");
        let close = cx.read(|cx| scope.close_pty(cx, &pty));
        assert!(matches!(
            foreground.block_test(close),
            WriteOutcome::Confirmed(())
        ));
        loop {
            match foreground.block_test(link.recv()).unwrap() {
                pty::Event::Exited => break,
                pty::Event::Changed { .. } => {}
                pty::Event::Ready { .. } => panic!("unexpected replay boundary"),
                pty::Event::InputRefused(error) => panic!("{error}"),
                pty::Event::Leader(_) => {}
                pty::Event::Snapshot { .. } => panic!("unexpected snapshot"),
            }
        }
        let invalid = cx.read(|cx| scope.open_pty(cx, host_dir.path().join("missing")));
        assert!(matches!(
            foreground.block_test(invalid),
            WriteOutcome::Refused(_)
        ));
    }

    struct TestWrite {
        started: usize,
        release: Option<sync::Receiver<()>>,
        cancelled: Arc<std::sync::atomic::AtomicBool>,
    }

    impl Global for TestWrite {}

    pub(super) fn test_write(cx: &mut App, scope: &ScopeId) -> Task<Result<()>> {
        let fixture = cx.global_mut::<TestWrite>();
        fixture.started += 1;
        let release = fixture.release.take().unwrap();
        let cancelled = fixture.cancelled.clone();
        let done = Activity::global(cx).update(cx, |activity, cx| {
            activity.run_op_in(
                scope.clone(),
                "/repo",
                "Write",
                move |core, id, _| {
                    let flag = core.ops.start(id);
                    let _ = release.recv();
                    cancelled.store(flag.load(Ordering::SeqCst), Ordering::SeqCst);
                },
                cx,
            )
        });
        cx.spawn(async move |_| {
            done.await;
            Ok(())
        })
    }

    #[gpui::test]
    fn an_accepted_write_survives_a_lost_ack_and_reconnect_without_replay(cx: &mut TestAppContext) {
        let mut host = cx.new_app();
        let _host = crate::boot(&mut host);
        let _client = crate::boot(cx);
        let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
        let (release, wait) = sync::channel();
        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        host.update(|cx| {
            cx.set_global(TestWrite {
                started: 0,
                release: Some(wait),
                cancelled: cancelled.clone(),
            });
        });
        let (tx, mut pipes) = mpsc::unbounded();
        let remote = cx.update(|cx| {
            Remote::connect(
                "host".into(),
                workspace,
                move || {
                    let (client, host) = Pipe::pair();
                    tx.unbounded_send(host).unwrap();
                    std::future::ready(Ok(client))
                },
                cx,
            )
        });
        let foreground = cx.foreground_executor();
        let pipe = foreground.block_test(pipes.next()).unwrap();
        let feed = host.update(|cx| serve_local(cx, pipe));
        cx.run_until_parked();
        let (scope, boot) = cx.read(|cx| {
            let route = remote.read(cx);
            assert_eq!(route.state(), &LinkState::Online);
            let scope = route.scope().clone();
            let activity = Activity::global(cx);
            let (boot, ops) = activity.read(cx).host_ops(scope.id()).unwrap();
            assert!(ops.is_empty());
            (scope, boot.to_owned())
        });
        let old_ticket = scope.stamp().flatten().unwrap();
        let write = cx.read(|cx| scope.write_call(cx, Some(&boot), Call::TestWrite, written));
        let pipe = foreground.block_test(pipes.next()).unwrap();
        let ack = host.update(|cx| serve_local(cx, pipe));
        cx.run_until_parked();
        let id = host.read(|cx| {
            assert_eq!(cx.global::<TestWrite>().started, 1);
            Activity::global(cx).read(cx).ops[0].id
        });
        drop(ack);
        drop(feed);
        assert!(matches!(
            foreground.block_test(write),
            WriteOutcome::Unknown
        ));
        cx.run_until_parked();
        cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Reconnecting));
        let offline = cx.read(|cx| scope.write_call(cx, Some(&boot), Call::TestWrite, written));
        assert!(matches!(
            foreground.block_test(offline),
            WriteOutcome::Refused(_)
        ));

        cx.executor().advance_clock(Duration::from_secs(1));
        let pipe = foreground.block_test(pipes.next()).unwrap();
        let _feed = host.update(|cx| serve_local(cx, pipe));
        cx.run_until_parked();
        cx.read(|cx| {
            assert_eq!(remote.read(cx).state(), &LinkState::Online);
            let activity = Activity::global(cx);
            let (seen, ops) = activity.read(cx).host_ops(scope.id()).unwrap();
            assert_eq!((seen, ops[0].id), (boot.as_str(), id));
            assert!(activity.read(cx).ops.is_empty());
        });

        let (mut stale, pipe) = Pipe::pair();
        let _stale = host.update(|cx| serve_local(cx, pipe));
        let outcome = foreground.block_test(async {
            stale
                .send(&Request::Start {
                    id: request_id(),
                    workspace: scope.id().workspace.clone(),
                    version: Version::current(),
                    ticket: Some(old_ticket),
                    call: Box::new(Call::CancelOp { op: id }),
                    cancelled: false,
                })
                .await
                .unwrap();
            stale.recv::<Response>().await.unwrap()
        });
        assert!(matches!(outcome.reply, Reply::Refused(_)));

        let cancel = cx.read(|cx| Activity::cancel_host_op(&scope, &boot, id, cx));
        let pipe = foreground.block_test(pipes.next()).unwrap();
        let _ack = host.update(|cx| serve_local(cx, pipe));
        assert!(matches!(
            foreground.block_test(cancel),
            WriteOutcome::Confirmed(())
        ));
        release.send(()).unwrap();
        crate::wait_until(&mut host, |cx| Activity::global(cx).read(cx).ops.is_empty());
        assert!(cancelled.load(Ordering::SeqCst));
        assert_eq!(host.read(|cx| cx.global::<TestWrite>().started), 1);
        cx.executor().advance_clock(blocking::FRAME);
        cx.run_until_parked();
        cx.read(|cx| {
            assert!(
                Activity::global(cx)
                    .read(cx)
                    .host_ops(scope.id())
                    .unwrap()
                    .1
                    .is_empty()
            );
        });
    }

    #[gpui::test]
    fn dropping_app_during_in_flight_writes_resolves_to_unknown(cx: &mut TestAppContext) {
        let mut local = cx.new_app();
        let _local_dir = crate::boot(&mut local);
        let (release, wait) = sync::channel();
        local.update(|cx| {
            cx.set_global(TestWrite {
                started: 0,
                release: Some(wait),
                cancelled: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            });
        });
        let local_write = local.read(|cx| {
            let scope = Workspace::get(cx).scope().clone();
            scope.write_call(cx, None, Call::TestWrite, written)
        });
        local.run_until_parked();
        drop(local);
        assert!(matches!(
            cx.foreground_executor().block_test(local_write),
            WriteOutcome::Unknown
        ));
        let _ = release.send(());

        let mut host = cx.new_app();
        let _host_dir = crate::boot(&mut host);
        let mut client = cx.new_app();
        let _client_dir = crate::boot(&mut client);
        let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
        let (tx, mut pipes) = mpsc::unbounded();
        let remote = client.update(|cx| {
            Remote::connect(
                "host".into(),
                workspace,
                move || {
                    let (c, h) = Pipe::pair();
                    tx.unbounded_send(h).unwrap();
                    std::future::ready(Ok(c))
                },
                cx,
            )
        });
        let foreground = cx.foreground_executor();
        let pipe = foreground.block_test(pipes.next()).unwrap();
        let _feed = host.update(|cx| serve_local(cx, pipe));
        client.run_until_parked();
        let remote_write = client.read(|cx| {
            let scope = remote.read(cx).scope().clone();
            let boot = Activity::global(cx)
                .read(cx)
                .host_ops(scope.id())
                .unwrap()
                .0
                .to_owned();
            scope.write_call(cx, Some(&boot), Call::TestWrite, written)
        });
        client.run_until_parked();
        drop(remote);
        drop(client);
        assert!(matches!(
            foreground.block_test(remote_write),
            WriteOutcome::Unknown
        ));
    }

    #[gpui::test]
    fn dropping_app_during_local_host_update_resolves_to_unknown(cx: &mut TestAppContext) {
        struct HoldRestart {
            started: std::sync::Mutex<Option<sync::Sender<()>>>,
            release: std::sync::Mutex<Option<sync::Receiver<()>>>,
        }
        impl update::HostInstaller for HoldRestart {
            fn install(&self, _: &str, _: &detached_core::state::Cancel) -> Result<()> {
                Ok(())
            }
            fn restart(&self) -> Result<()> {
                if let Some(tx) = self.started.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                if let Some(rx) = self.release.lock().unwrap().take() {
                    let _ = rx.recv();
                }
                Ok(())
            }
        }

        let mut local = cx.new_app();
        let _dir = crate::boot(&mut local);
        let (started_tx, started_rx) = sync::channel();
        let (release_tx, release_rx) = sync::channel();
        local.update(|cx| {
            update::serve_host(
                HoldRestart {
                    started: std::sync::Mutex::new(Some(started_tx)),
                    release: std::sync::Mutex::new(Some(release_rx)),
                },
                cx,
            );
        });
        let target = local.read(|cx| HostUpdateTarget {
            scope: Workspace::get(cx).scope().clone(),
            boot: None,
        });
        let task = local.update(|cx| target.confirm(cx, HostAction::Restart));
        local.run_until_parked();
        started_rx
            .recv_timeout(detached_core::testutil::scaled(Duration::from_secs(10)))
            .unwrap();
        drop(local);
        assert!(matches!(
            cx.foreground_executor().block_test(task),
            WriteOutcome::Unknown
        ));
        let _ = release_tx.send(());
    }

    fn boot(cx: &mut TestAppContext, sb: Sandbox) -> tempfile::TempDir {
        cx.update(|cx| crate::init(Arc::new(sb.state), cx));
        crate::wait_until(cx, |cx| {
            crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
        });
        sb.dir
    }

    fn history(sb: &Sandbox, count: usize) -> PathBuf {
        sb.git(sb.dir.path(), &["init", "-q", "repo"]);
        let repo = sb.path("repo");
        let mut import = String::new();
        for n in 1..=count {
            let subject = format!("host {n}");
            writeln!(
                import,
                "commit refs/heads/main\nmark :{n}\ncommitter Test <t@e> {} +0000\ndata {}\n{subject}",
                1_000_000_000 + n,
                subject.len()
            )
            .unwrap();
            if n > 1 {
                writeln!(import, "from :{}", n - 1).unwrap();
            }
            import.push('\n');
        }
        runner::run(
            &sb.state.env(),
            &repo,
            &["fast-import", "--quiet"],
            Kind::Write,
            Opts {
                input: Some(import.into_bytes()),
                ..Opts::default()
            },
        )
        .unwrap()
        .ok()
        .unwrap();
        repo
    }

    fn head() -> LogQuery {
        LogQuery {
            refs: LogRefs::Head,
            path: None,
            text: None,
            author: None,
        }
    }

    #[gpui::test]
    fn loopback_reads_the_host_and_streams_in_order(cx: &mut TestAppContext) {
        const COMMITS: usize = 503;
        let host = Sandbox::new();
        let repo = history(&host, COMMITS);
        let host_head = host.git(&repo, &["rev-parse", "HEAD"]);
        std::fs::write(repo.join("host.txt"), "host").unwrap();
        let mut host_cx = cx.new_app();
        let host_dir = boot(&mut host_cx, host);
        let scope = host_cx.update(|cx| Scope::loopback("host".into(), "workspace".into(), cx));

        let mut client = Sandbox::new();
        client.git(client.dir.path(), &["init", "-q", "repo"]);
        let client_repo = client.path("repo");
        let client_head = client.commit(&client_repo, "client.txt", "client", "client");
        client.state.env.get_mut().unwrap().vars.extend([
            (
                "GIT_DIR".into(),
                client_repo.join(".git").display().to_string(),
            ),
            ("GIT_WORK_TREE".into(), client_repo.display().to_string()),
        ]);
        let client_config = client.state.config_dir.clone();
        let _client = boot(cx, client);
        let repo = repo.display().to_string();

        cx.executor().allow_parking();
        let local = Scope::local("client".into());
        let status = cx.update(|cx| local.status(cx, repo.clone()));
        assert_eq!(
            cx.foreground_executor().block_test(status).unwrap().head,
            Some(client_head)
        );
        let status = cx.update(|cx| scope.status(cx, repo.clone()));
        let status = cx.foreground_executor().block_test(status).unwrap();
        assert_eq!(status.head, Some(host_head));
        assert_eq!(status.changes[0].path, "host.txt");

        let subjects = Rc::new(RefCell::new(Vec::new()));
        let sink = subjects.clone();
        let (_query, task) = cx.update(|cx| {
            scope.log(cx, repo.clone(), head(), move |batch, cx| {
                assert_eq!(crate::core(cx).config_dir, client_config);
                sink.borrow_mut()
                    .extend(batch.into_iter().map(|row| row.subject));
            })
        });
        assert!(!cx.foreground_executor().block_test(task).unwrap());
        let expected: Vec<_> = (1..=COMMITS).rev().map(|n| format!("host {n}")).collect();
        assert_eq!(*subjects.borrow(), expected);

        let (query, task) = cx.update(|cx| {
            scope.log(cx, repo, head(), |_, _| {
                panic!("cancelled log emitted rows")
            })
        });
        drop(query);
        assert!(matches!(
            cx.foreground_executor().block_test(task),
            Err(Error::Cancelled)
        ));

        let missing = host_dir.path().join("missing").display().to_string();
        let (_query, task) = cx.update(|cx| {
            scope.log(cx, missing, head(), |_, _| {
                panic!("failed log emitted rows")
            })
        });
        assert!(matches!(
            cx.foreground_executor().block_test(task),
            Err(Error::Other(message)) if message.contains("missing")
        ));
    }

    #[gpui::test]
    fn dropping_a_started_query_sends_its_request_id(cx: &mut TestAppContext) {
        let (client, mut host) = Pipe::pair();
        let pipe = RefCell::new(Some(client));
        let scope = Scope::remote("host".into(), "workspace".into(), move || {
            std::future::ready(Ok(pipe.borrow_mut().take().unwrap()))
        });
        let (query, task) = cx.update(|cx| scope.log(cx, "repo".into(), head(), |_, _| {}));
        let foreground = cx.foreground_executor();
        let request = foreground.block_test(host.rx.next()).unwrap();
        assert!(matches!(
            decode::<Request>(&request).unwrap(),
            Request::Start { id, workspace, cancelled: false, .. }
                if id == query.id && workspace == "workspace"
        ));
        let id = query.id;
        drop(query);
        let cancel = foreground.block_test(host.rx.next()).unwrap();
        check_cancel(&cancel, id).unwrap();
        let reply = Response {
            id,
            reply: Reply::Cancelled,
        };
        foreground
            .block_test(host.tx.send(encode(&reply).unwrap()))
            .unwrap();
        assert!(matches!(foreground.block_test(task), Err(Error::Cancelled)));
    }

    #[test]
    fn frames_require_one_complete_payload() {
        let mut bytes = encode(&Request::Cancel { id: 7 }).unwrap();
        check_cancel(&bytes, 7).unwrap();
        assert!(check_cancel(&bytes, 8).is_err());
        assert!(decode::<Request>(&bytes[..bytes.len() - 1]).is_err());
        bytes.push(0);
        assert!(decode::<Request>(&bytes).is_err());
    }
}
