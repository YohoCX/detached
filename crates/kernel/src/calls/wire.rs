use std::collections::HashMap;
use std::path::PathBuf;

use detached_core::error::{Error, Result};
use detached_core::git::diff::TextWrite;
use detached_core::types::{
    FileMatch, FindQuery, Folders, LogQuery, LogRow, PullResult, RepoInfo, RepoStatus,
    WorkingLineCounts,
};
use futures::channel::mpsc;
use futures::{SinkExt, StreamExt};
use gpui::AsyncApp;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::chat::{
    ArchiveHistory, AskAnswer, Attachment, ChatAction, ChatQuery, ChatRef, Earlier, HistoryEdit,
    OpenChat,
};
use super::council::{CouncilAction, CouncilRef};
use super::files::{FileRead, FileSettingsEdit, FileSource, FileStamp, OpenedFile, PreviewDocs};
use super::forge::{ForgeEdit, ForgeRead, ForgeView};
use super::git::{SyncOp, WorktreeEdit, WorktreeRecipe};
use super::history::{CommitComparison, CommitView, FindMatch};
use super::jira::{JiraEdit, JiraRead, JiraView};
use super::repos::{BranchEdit, BranchResult, OwnCommits, WorkspaceEdit};
use super::review::{self, FindingRef, FixAction};
use super::settings::{SettingsEdit, SettingsPage};
use super::worksets::{EditSession, RunWorkset, WorksetQuery, WorksetReply};
use crate::doc::{DiffDoc, Location};
use crate::proc;
use crate::pty;
use crate::remote::devices;
use crate::remote::{self, Ticket, Version};
use crate::secrets::EnvEdit;
use crate::sharing::{Sharing, SharingEdit};
use crate::update::{HostAction, HostStatus};

pub(super) const BUFFER: usize = 4;
pub const MAX_FRAME: usize = 32 * 1024 * 1024;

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
        /// `sha` is its head: no branch is named while it has no commits of its own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worktree: Option<String>,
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
    FileStamps {
        repo: String,
        paths: Vec<String>,
    },
    CompareFiles {
        repo: String,
        base: String,
        /// Where the work that began at `base` goes.
        #[serde(default)]
        target: Option<String>,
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
    Docs {
        repo: String,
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
    PluginFilesTakers {
        path: String,
    },
    PluginFileRead {
        plugin: String,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        environment: Option<String>,
    },
    PluginFileRun {
        plugin: String,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
        text: String,
        mark: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        environment: Option<String>,
        #[serde(default)]
        screen: bool,
    },
    PluginFileComplete {
        plugin: String,
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
        text: String,
        line: u32,
        column: u32,
    },
    PluginFileEnvironments {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
    },
    PluginFileWaiting {
        plugin: String,
    },
    PluginPrivateFiles {
        repo: String,
    },
    PluginFileKeep {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        environment: Option<String>,
        name: String,
        value: String,
        to: detached_core::plugins::files::Keep,
    },
    PluginPrivateNew {
        repo: String,
        kind: String,
        name: String,
    },
    PluginPrivateMove {
        repo: String,
        kind: String,
        name: String,
        share: bool,
    },
    EnvOverrides {
        checkout: String,
    },
    SecretHosts {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repo: Option<String>,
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        since: Option<u64>,
    },
    GateLog {
        repo: String,
        id: String,
        offset: u64,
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
    FindRepos {
        folder: String,
    },
    Branches {
        repo: String,
    },
    WorktreeRecipe {
        repo: String,
    },
    OwnCommits {
        repo: String,
        of: OwnCommits,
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
        /// The mission whose strip shows it.
        #[serde(default)]
        session: Option<String>,
    },
    NamePty {
        pty: pty::Id,
        name: Option<String>,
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

impl Call {
    /// The first level of `Version` that knows the call.
    pub(crate) fn level(&self) -> u32 {
        match self {
            Self::GateLog { .. } => 3,
            Self::EditForge { edit, .. } => edit.level(),
            Self::FileStamps { .. }
            | Self::Docs { .. }
            | Self::EditWorkspace(WorkspaceEdit::Relocate { .. })
            | Self::WorksetQuery(WorksetQuery::RepoCandidates(_))
            | Self::SecretHosts { .. }
            | Self::EditEnv(crate::secrets::EnvEdit::RemoveSecretHost(_))
            | Self::ChatQuery(ChatQuery::Search { .. }) => 2,
            Self::CouncilAction {
                action: CouncilAction::Seen,
                ..
            }
            | Self::WorksetQuery(
                WorksetQuery::Models | WorksetQuery::Plan(_) | WorksetQuery::Load(_),
            )
            | Self::OpenChat(OpenChat::Tab { .. })
            | Self::OwnCommits { .. } => 1,
            Self::EditSettings(edit) => edit.level(),
            _ => 0,
        }
    }

    /// All but what only reads: a call that is not known to is a write.
    pub(super) fn is_write(&self) -> bool {
        !matches!(
            self,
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
                | Self::FileStamps { .. }
                | Self::CompareFiles { .. }
                | Self::ResolveFiles { .. }
                | Self::Forge { .. }
                | Self::JiraRead(_)
                | Self::SessionsForMr { .. }
                | Self::ReadSettings { .. }
                | Self::Skills { .. }
                | Self::Docs { .. }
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
                | Self::PluginFilesTakers { .. }
                | Self::PluginFileRead { .. }
                | Self::PluginFileRun { .. }
                | Self::PluginFileComplete { .. }
                | Self::PluginFileEnvironments { .. }
                | Self::PluginFileWaiting { .. }
                | Self::PluginPrivateFiles { .. }
                | Self::EnvOverrides { .. }
                | Self::SecretHosts { .. }
                | Self::ProcessDefinitions { .. }
                | Self::CheckScripts { .. }
                | Self::ProcessLog { .. }
                | Self::GateLog { .. }
                | Self::Ports
                | Self::Sessions { .. }
                | Self::ReadSharing { .. }
                | Self::PreviewSharing { .. }
                | Self::WorkHistory
                | Self::ReportManifest(_)
                | Self::ReportChunk { .. }
                | Self::VerifyAccount(_)
                | Self::Folders { .. }
                | Self::FindRepos { .. }
                | Self::Branches { .. }
                | Self::OwnCommits { .. }
                | Self::WorktreeRecipe { .. }
                | Self::HostUpdateStatus
                | Self::RemoteInfo
                | Self::CheckNetwork
                | Self::ReadLimits
                | Self::PreviewAcceptance(_)
                | Self::WorksetQuery(_)
                | Self::ChatQuery(_)
                | Self::PromptReceipt { .. }
                | Self::CouncilHistory { .. }
        )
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

    /// The first word of a client that watches `workspace`.
    #[cfg(any(test, feature = "testutil"))]
    pub async fn subscribe(&mut self, workspace: String) -> Result<()> {
        let version = Version::current();
        self.send(&Request::Subscribe { workspace, version }).await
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
        /// The device compares the words of both keys and says what it sees.
        #[serde(default)]
        both: bool,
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<pty::Size>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        from_kept: bool,
    },
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Response {
    pub(super) id: u64,
    pub(super) reply: Reply,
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
    PreviewDocs(PreviewDocs),
    FileRead(FileRead),
    InlineImage(Option<String>),
    FilePatch(detached_core::git::patch::FilePatch),
    FileStamps(HashMap<String, Option<FileStamp>>),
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
    FoundRepos(Vec<RepoInfo>),
    Branches(detached_core::types::Branches),
    OwnCommits(HashMap<String, Vec<String>>),
    WorktreeRecipe(Option<WorktreeRecipe>),
    SettingsPage(Box<SettingsPage>),
    Skills(detached_core::skills::Skills),
    Docs(detached_core::docs::Docs),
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
    PluginFilesTakers(Vec<detached_core::plugins::files::Taker>),
    PluginFileRead(detached_core::plugins::files::ReadResult),
    PluginFileRun(detached_core::plugins::files::RunResult),
    PluginFileComplete(detached_core::plugins::files::CompleteResult),
    PluginFileEnvironments(Vec<String>),
    PluginFileWaiting(Option<String>),
    PluginFileKept,
    PluginPrivateFiles(Vec<crate::plugins::files::PrivateGroup>),
    PluginPrivatePath(PathBuf),
    EnvOverrides([detached_core::secrets::Profiles; 2]),
    SecretHosts(Vec<detached_core::plugins::host::SecretHost>),
    ProcessDefinitions(Vec<detached_core::processes::Entry>),
    ProcessExists(String),
    CheckScripts(Vec<detached_core::processes::scripts::Candidate>),
    ProcessLog(proc::LogReply),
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
    GateLog(detached_core::processes::gate::LogPage),
    Limits(detached_core::limits::Snapshot),
    FixPreview(Box<(detached_core::council::run::Preview, String)>),
    ChatOpened(ChatRef),
    ChatGone(Earlier),
    ChatHistory(Vec<detached_core::backend::Past>),
    PromptReceipt(Option<crate::session::PromptState>),
    ChatArchive(ArchiveHistory),
    ChatTranscript(Vec<detached_core::backend::Update>),
    ChatSearch(Vec<String>),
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
    Error::Link("The link to the other machine broke off")
}

pub(super) fn response(id: u64, response: Response) -> Result<Reply> {
    (response.id == id)
        .then_some(response.reply)
        .ok_or_else(invalid)
}

pub(crate) fn invalid() -> Error {
    Error::Link("Detached does not understand this request")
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

pub(super) fn payload(bytes: &[u8]) -> Result<&[u8]> {
    let (len, body) = bytes.split_first_chunk::<4>().ok_or_else(invalid)?;
    if body.len() != u32::from_be_bytes(*len) as usize || body.len() > MAX_FRAME {
        return Err(invalid());
    }
    Ok(body)
}

pub(crate) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(payload(bytes)?).map_err(|_| invalid())
}

/// The same, off the UI thread when there is much of it.
pub(crate) async fn decode_apart<T: DeserializeOwned + Send + 'static>(
    bytes: Vec<u8>,
    cx: &AsyncApp,
) -> Result<T> {
    if bytes.len() <= 64 * 1024 {
        return decode(&bytes);
    }
    let read = async move { decode(&bytes) };
    cx.background_executor().spawn(read).await
}
